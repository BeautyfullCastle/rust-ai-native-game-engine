//! The license file of the import dialog: found files, the system file dialog
//! and text files dropped from outside. Any change clears the acknowledgement.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Button, Context, TextEdit, Ui};

use super::glb_import::{Form, Stage};
use super::EditorApp;
use crate::asset_files::Job;
use crate::license_files::{candidates, is_text_drop, Candidate};

const LBL_LICENSE: &str = "License file";
const BTN_CHOOSE: &str = "Choose file\u{2026}";
const NEEDED: &str = "The importer needs a text file that is not empty (UTF-8, at most 1 MiB), \
    for example with the terms of use, or with the author's name for your own work.";
const DROP_TEXT: &str = "You can also drop a .txt or .md file on the window.";
const LIST_ROWS: f32 = 5.0;

/// Opens a file dialog for an owner window in a folder. `None` means cancelled.
pub type Chooser =
    Arc<dyn Fn(isize, &Path) -> Result<Option<PathBuf>, String> + Send + Sync>;

/// What the import dialog calls outside the editor, replaceable by tests.
#[derive(Clone, Default)]
pub struct ImportHooks {
    /// Used in place of the system file dialog.
    pub choose_license: Option<Chooser>,
    /// Runs on the import thread before the import starts.
    pub before_import: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// The one open file dialog, and the form that asked for it.
pub(super) struct Choosing {
    form: u64,
    job: Job<Result<Option<PathBuf>, String>>,
}

pub(super) enum Found {
    Looking(Job<Vec<Candidate>>),
    Listed(Vec<Candidate>),
}

impl Found {
    pub(super) fn look(source: PathBuf, root: PathBuf, ctx: &Context) -> Found {
        let ctx = ctx.clone();
        let work = move |_: &_| candidates(&source, &root);
        match Job::spawn(work, move || ctx.request_repaint()) {
            Ok(job) => Found::Looking(job),
            Err(_) => Found::Listed(Vec::new()),
        }
    }

    pub(super) fn poll(&mut self) {
        let Found::Looking(job) = self else {
            return;
        };
        if let Some(answer) = job.poll() {
            *self = Found::Listed(answer.unwrap_or_default());
        }
    }
}

impl Form {
    fn set_license(&mut self, license: String) {
        if self.license != license {
            self.license = license;
            self.license_changed();
        }
    }

    fn license_changed(&mut self) {
        self.reviewed = false;
        self.error = None;
    }
}

/// True when the file dialog was asked for.
pub(super) fn license_fields(ui: &mut Ui, form: &mut Form, can_choose: bool) -> bool {
    let label = ui.label(LBL_LICENSE);
    let field = TextEdit::singleline(&mut form.license)
        .hint_text("Path of the license text file")
        .desired_width(ui.available_width());
    if ui.add(field).labelled_by(label.id).changed() {
        form.license_changed();
    }
    // A long path shows only its start in the field.
    if let Some(name) = Path::new(form.license.trim()).file_name() {
        let chosen = egui::Label::new(format!("Chosen file: {}", name.to_string_lossy()));
        ui.add(chosen.wrap());
    }
    let choose = can_choose && ui.button(BTN_CHOOSE).clicked();
    ui.weak(DROP_TEXT);
    found_list(ui, form);
    if form.license.trim().is_empty() {
        ui.label(NEEDED);
    }
    choose
}

fn found_list(ui: &mut Ui, form: &mut Form) {
    let listed = match &form.found {
        Found::Looking(_) => {
            ui.weak("Looking for license files");
            return;
        }
        Found::Listed(listed) if listed.is_empty() => {
            ui.weak("No license file was found near the model.");
            return;
        }
        Found::Listed(listed) => listed,
    };
    ui.label("Found files (choose the one that covers this model):");
    let mut picked = None;
    let height = ui.spacing().interact_size.y * LIST_ROWS;
    egui::ScrollArea::vertical()
        .id_salt("glb_licenses")
        .max_height(height)
        .show(ui, |ui| {
            for found in listed {
                let path = found.path.display().to_string();
                let row = Button::selectable(form.license == path, &found.label).truncate();
                if ui.add(row).on_hover_text(&path).clicked() {
                    picked = Some(path);
                }
            }
        });
    if let Some(path) = picked {
        form.set_license(path);
    }
}

impl EditorApp {
    pub(super) fn can_choose_license(&self) -> bool {
        cfg!(windows) || self.import_hooks.choose_license.is_some()
    }

    fn chooser(&self) -> Option<(Chooser, isize)> {
        if let Some(chooser) = &self.import_hooks.choose_license {
            return Some((chooser.clone(), 0));
        }
        #[cfg(windows)]
        return Some((
            Arc::new(crate::asset_files::choose_text_file),
            crate::asset_files::active_window(),
        ));
        #[cfg(not(windows))]
        None
    }

    pub(super) fn open_license_chooser(&mut self, ctx: &Context) {
        if self.ui.glb_import.choosing.is_some() {
            return;
        }
        let chooser = self.chooser();
        let (Some((choose, owner)), Some(form)) = (chooser, &mut self.ui.glb_import.form) else {
            return;
        };
        let folder = form.source.parent().unwrap_or(&form.source).to_path_buf();
        let ctx = ctx.clone();
        let job = Job::spawn(move |_| choose(owner, &folder), move || ctx.request_repaint());
        match job {
            Ok(job) => self.ui.glb_import.choosing = Some(Choosing { form: form.id, job }),
            Err(error) => form.error = Some(error.to_string()),
        }
    }

    pub(super) fn finish_license_chooser(&mut self) {
        let state = &mut self.ui.glb_import;
        let Some(choosing) = &state.choosing else {
            return;
        };
        let Some(answer) = choosing.job.poll() else {
            return;
        };
        let asked = choosing.form;
        state.choosing = None;
        // The dialog that asked may be closed by now.
        let Some(form) = state.form.as_mut().filter(|form| form.id == asked) else {
            return;
        };
        match answer.map_err(String::from).and_then(|result| result) {
            Ok(Some(path)) => form.set_license(path.display().to_string()),
            Ok(None) => {}
            Err(error) => form.error = Some(error),
        }
    }

    /// A file that is not a model, dropped from outside while the dialog is open.
    pub(super) fn take_license_drop(&mut self, paths: &[PathBuf]) {
        let Some(form) = &mut self.ui.glb_import.form else {
            return;
        };
        if !matches!(form.stage, Stage::Asking) {
            return self.editor.error("The license cannot change after the import started");
        }
        match paths {
            [path] if is_text_drop(path) && path.is_file() => {
                form.set_license(path.display().to_string());
            }
            [_] => form.error = Some("Drop a .txt, .md or LICENSE file for the license".into()),
            _ => form.error = Some("Drop one license file at a time".into()),
        }
    }
}
