use crate::{Editor, Mode};
use orr_sample::windows_export::{self, ExportOptions, ExportReport};
use std::{path::Path, path::PathBuf, sync::mpsc};

enum Completed {
    Measured { path: String, sha256: String },
    Exported(Box<ExportReport>),
}

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    pub project: String,
    pub runtime: String,
    pub runtime_sha256: String,
    pub output: String,
    pub trusted_runtime: bool,
    pub status: String,
    pub last_output: Option<PathBuf>,
    pub last_digest: Option<String>,
    /// The start file of the last finished export, found in its manifest.
    pub last_launcher: Option<PathBuf>,
    failed: bool,
    pending: Option<mpsc::Receiver<Result<Completed, String>>>,
}

impl Panel {
    // Consent applies to this path and these bytes, not to later selections.
    fn set_runtime_identity(&mut self, runtime: String, sha256: String) {
        if self.runtime != runtime || self.runtime_sha256 != sha256 {
            self.trusted_runtime = false;
        }
        self.runtime = runtime;
        self.runtime_sha256 = sha256;
    }

    /// Sets the message of the panel. A failure is drawn in the error color.
    fn say(&mut self, text: impl Into<String>, failed: bool) {
        self.status = text.into();
        self.failed = failed;
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn use_current_scene(&mut self, scene: Option<&Path>) {
        if self.busy() {
            return;
        }
        if let Some(root) = scene.and_then(Path::parent).and_then(|parent| {
            parent
                .ancestors()
                .take(16)
                .find(|root| root.join("orr.project.json").is_file())
        }) {
            self.project = root.display().to_string();
        }
    }

    pub fn poll(&mut self) {
        let Some(pending) = &self.pending else { return };
        let result = match pending.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("Export worker disconnected; inspect the destination before retrying".into())
            }
        };
        self.pending = None;
        match result {
            Ok(Completed::Measured { path, sha256 }) if self.runtime == path => {
                self.set_runtime_identity(path, sha256);
                self.say("Runtime measured. Its hash does not establish trust; confirm trusted code separately.", false);
            }
            Ok(Completed::Measured { .. }) => {
                self.say("Runtime path changed; measure the selected executable again.", true);
            }
            Ok(Completed::Exported(report)) => {
                self.say(
                    format!(
                        "Export complete: {} project files; initial checksum {}",
                        report.project_files, report.manifest.payload.initial_checksum
                    ),
                    false,
                );
                self.last_launcher = report
                    .manifest
                    .payload
                    .files
                    .iter()
                    .find(|file| file.path.ends_with(".cmd") && !file.path.contains(['/', '\\']))
                    .map(|file| report.output.join(&file.path));
                self.last_output = Some(report.output);
                self.last_digest = Some(report.content_digest);
            }
            Err(error) => self.say(format!("Export failed: {error}"), true),
        }
    }

    pub fn measure(&mut self) -> bool {
        if self.busy() {
            return false;
        }
        let path = self.runtime.clone();
        let (sender, receiver) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("orr-export-measure".into())
            .spawn(move || {
                let result = windows_export::measure_runtime(Path::new(&path)).map(|measured| {
                    Completed::Measured {
                        path,
                        sha256: measured.sha256,
                    }
                });
                let _ = sender.send(result);
            });
        match worker {
            Ok(_) => {
                self.pending = Some(receiver);
                self.say("Measuring the selected runtime…", false);
                true
            }
            Err(error) => {
                self.say(format!("Cannot start runtime measurement: {error}"), true);
                false
            }
        }
    }

    pub fn export(&mut self, editor: &mut Editor, presentation_dirty: bool) -> bool {
        if self.busy() {
            return false;
        }
        if presentation_dirty {
            self.say(
                "Apply or discard camera drafts and save camera/model sidecars before exporting; scene Save does not save those sidecars.",
                true,
            );
            return false;
        }
        if !self.trusted_runtime {
            self.say("Explicitly confirm that this runtime is known trusted code before exporting.", true);
            return false;
        }
        let (scene, checksum) = match editor.windows_export_scene() {
            Ok(stamp) => stamp,
            Err(error) => {
                self.say(error, true);
                return false;
            }
        };
        let options = ExportOptions {
            project: PathBuf::from(self.project.trim()),
            runtime: PathBuf::from(self.runtime.trim()),
            runtime_sha256: self.runtime_sha256.trim().to_string(),
            output: PathBuf::from(self.output.trim()),
            trusted_runtime: self.trusted_runtime,
            source_revision: None,
        };
        let (sender, receiver) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("orr-windows-export".into())
            .spawn(move || {
                let result = windows_export::export_room_for_scene(&options, &scene, checksum)
                    .map(|report| Completed::Exported(Box::new(report)));
                let _ = sender.send(result);
            });
        match worker {
            Ok(_) => {
                self.pending = Some(receiver);
                self.last_output = None;
                self.last_digest = None;
                self.last_launcher = None;
                self.say("Exporting the saved Room project and checking its runtime…", false);
                true
            }
            Err(error) => {
                self.say(format!("Cannot start export: {error}"), true);
                false
            }
        }
    }

    pub fn show(&mut self, context: &egui::Context, editor: &mut Editor, presentation_dirty: bool) {
        self.poll();
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("Export Windows game").open(&mut open).default_width(560.0).show(context, |ui| {
            ui.label("Exports the saved Room project. Save the scene, model bindings and camera first.");
            ui.label("Supply a known trusted, already-built Windows x86-64 Room runtime. A hash is not authentication.");
            ui.add_enabled_ui(!self.busy(), |ui| {
                field(ui, "Export project", &mut self.project);
                if ui.button("Use current project").clicked() {
                    self.use_current_scene(editor.path().as_deref());
                }
                let mut runtime = self.runtime.clone();
                let mut sha256 = self.runtime_sha256.clone();
                field(ui, "Runtime executable", &mut runtime);
                field(ui, "Runtime SHA-256", &mut sha256);
                self.set_runtime_identity(runtime, sha256);
                if ui.button("Check runtime SHA-256").clicked() {
                    self.measure();
                }
                field(ui, "Export destination", &mut self.output);
                ui.checkbox(&mut self.trusted_runtime, "I trust this runtime executable");
                if !self.trusted_runtime {
                    ui.label("Required: explicitly confirm runtime trust; a hash does not establish trust.");
                }
                let editable_room = editor.game().is_room() && editor.mode() == Mode::Edit && !editor.is_dirty() && !presentation_dirty;
                if ui.add_enabled(editable_room && self.trusted_runtime, egui::Button::new("Export Windows game")).clicked() {
                    self.export(editor, presentation_dirty);
                }
            });
            if self.busy() {
                ui.spinner();
                context.request_repaint_after(std::time::Duration::from_millis(40));
            }
            if !self.status.is_empty() {
                if self.failed {
                    ui.label(egui::RichText::new(format!("\u{26A0} {}", self.status)).color(crate::theme::ERROR));
                } else {
                    ui.label(&self.status);
                }
            }
            if let Some(output) = &self.last_output {
                ui.label(format!("Output: {}", output.display()));
                // The next action after a finished export: start the game from its own folder.
                let start = self.last_launcher.as_deref().unwrap_or(output);
                ui.label(egui::RichText::new(format!("Run the exported game: {}", start.display())).strong().color(crate::theme::TEXT_STRONG));
            }
            if let Some(digest) = &self.last_digest {
                ui.label(format!("Content digest: {digest}"));
            }
        });
        self.open = open;
    }
}

fn field(ui: &mut egui::Ui, label: &str, value: &mut String) {
    let label = ui.label(label);
    ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY))
        .labelled_by(label.id);
}

#[cfg(test)]
mod tests;
