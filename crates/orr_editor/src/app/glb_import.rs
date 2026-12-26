//! A dropped `.glb`: one dialog, the import on a background thread, then the
//! model goes where it was dropped.

use std::path::PathBuf;

use egui::{Context, TextEdit, Ui};

use super::file_drop::Place;
use super::EditorApp;
use crate::asset_files::Job;
use crate::glb_import::{find_license, name_problem, package_name, remove, run, Imported, Request};

const TITLE: &str = "Import model";
const LBL_NAME: &str = "Package name";
const LBL_LICENSE: &str = "License file";
const LBL_REVIEWED: &str = "I have reviewed rights to distribute this content";
const BTN_IMPORT: &str = "Import and place";
const FIELD_WIDTH: f32 = 420.0;
const NOTE_ROWS: f32 = 10.0;

#[derive(Default)]
pub(in crate::app) struct State {
    form: Option<Form>,
}

struct Form {
    source: PathBuf,
    file: String,
    name: String,
    license: String,
    reviewed: bool,
    place: Place,
    root: PathBuf,
    /// The scene the drop was made on.
    epoch: u64,
    stage: Stage,
    error: Option<String>,
}

enum Stage {
    Asking,
    Running(Job<Result<Imported, String>>),
    /// Placed, with what the conversion ignored or approximated.
    Notes(Vec<String>),
}

enum Choice {
    Import,
    Close,
}

impl State {
    pub(in crate::app) fn is_open(&self) -> bool {
        self.form.is_some()
    }

    pub(in crate::app) fn is_running(&self) -> bool {
        matches!(&self.form, Some(Form { stage: Stage::Running(_), .. }))
    }
}

impl EditorApp {
    pub(in crate::app) fn ask_glb_import(&mut self, source: PathBuf, place: Place) {
        let root = match self.models.drop_root(&self.editor) {
            Ok(root) => root,
            Err(error) => return self.editor.error(error),
        };
        let file = source.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let license = find_license(&source);
        self.ui.glb_import.form = Some(Form {
            name: package_name(&file),
            license: license.map_or_else(String::new, |path| path.display().to_string()),
            reviewed: false,
            source,
            file,
            place,
            root,
            epoch: self.editor.scene_load_epoch(),
            stage: Stage::Asking,
            error: None,
        });
    }

    /// Takes the answer of the import and draws the dialog.
    pub(in crate::app) fn glb_import_dialog(&mut self, ctx: &Context) {
        self.finish_glb_import(ctx);
        let Some(form) = &mut self.ui.glb_import.form else {
            return;
        };
        let mut choice = None;
        egui::Window::new(TITLE)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| choice = contents(ui, form));
        let running = matches!(form.stage, Stage::Running(_));
        if !running && ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            choice = Some(Choice::Close);
        }
        match choice {
            Some(Choice::Import) => self.start_glb_import(ctx),
            Some(Choice::Close) => self.ui.glb_import.form = None,
            None => {}
        }
    }

    fn start_glb_import(&mut self, ctx: &Context) {
        let Some(form) = &mut self.ui.glb_import.form else {
            return;
        };
        let folder = form.source.parent().unwrap_or(&form.source);
        let request = Request {
            license: folder.join(form.license.trim()),
            source: form.source.clone(),
            name: form.name.clone(),
            root: form.root.clone(),
            reviewed: form.reviewed,
        };
        let ctx = ctx.clone();
        let job = Job::spawn(move |_| run(&request), move || ctx.request_repaint());
        // Each attempt needs its own acknowledgement.
        form.reviewed = false;
        match job {
            Ok(job) => (form.stage, form.error) = (Stage::Running(job), None),
            Err(error) => form.error = Some(error.to_string()),
        }
    }

    fn finish_glb_import(&mut self, ctx: &Context) {
        let blocker = self.edit_blocker();
        // Placing needs rows that match the scene; wait for them.
        if blocker.is_none() && !self.editor.yard_rows_coherent() {
            return;
        }
        let Some(form) = &mut self.ui.glb_import.form else {
            return;
        };
        let Stage::Running(job) = &form.stage else {
            return;
        };
        let Some(answer) = job.poll() else {
            return;
        };
        let imported = match answer.map_err(String::from).and_then(|result| result) {
            Ok(imported) => imported,
            Err(error) => {
                (form.stage, form.error) = (Stage::Asking, Some(error));
                return;
            }
        };
        form.stage = Stage::Notes(imported.notes);
        let (root, package) = (form.root.clone(), imported.model.package.clone());
        let undo_install: Option<Box<dyn FnOnce() -> Result<(), String>>> = imported
            .added
            .then(|| Box::new(move || remove(&root, &package)) as _);
        let stale = form.epoch != self.editor.scene_load_epoch();
        let refused = blocker.or(stale.then_some("Another scene was opened"));
        if let Some(reason) = refused {
            form.error = Some(format!("Not imported: {reason}."));
            form.stage = Stage::Asking;
            if let Some(Err(error)) = undo_install.map(|undo| undo()) {
                self.editor.error(format!("The package stays installed: {error}"));
            }
            return;
        }
        let name = if imported.added {
            form.file.clone()
        } else {
            format!("{} (already installed as {})", form.file, imported.model.package)
        };
        let done = matches!(&form.stage, Stage::Notes(notes) if notes.is_empty());
        let place = form.place.clone();
        if done {
            self.ui.glb_import.form = None;
        }
        self.place_model(&name, place, imported.model, undo_install);
        self.ui.files.scan(ctx);
    }
}

fn contents(ui: &mut Ui, form: &mut Form) -> Option<Choice> {
    ui.strong(&form.file);
    if let Stage::Notes(notes) = &form.stage {
        show_notes(ui, notes);
        return ui.button("Close").clicked().then_some(Choice::Close);
    }
    let idle = matches!(form.stage, Stage::Asking);
    ui.add_enabled_ui(idle, |ui| {
        let label = ui.label(LBL_NAME);
        let name = TextEdit::singleline(&mut form.name).desired_width(FIELD_WIDTH);
        ui.add(name).labelled_by(label.id);
        let label = ui.label(LBL_LICENSE);
        let license = TextEdit::singleline(&mut form.license)
            .hint_text("Path of the license text file")
            .desired_width(FIELD_WIDTH);
        if ui.add(license).labelled_by(label.id).changed() {
            form.reviewed = false;
        }
        ui.checkbox(&mut form.reviewed, LBL_REVIEWED);
    });
    let missing = name_problem(&form.name)
        .or(form.license.trim().is_empty().then_some("Type the license file."))
        .or((idle && !form.reviewed).then_some("Tick the acknowledgement to import."));
    if let Some(error) = &form.error {
        ui.colored_label(crate::theme::WARN, error);
    }
    let mut choice = None;
    if !idle {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Importing and installing");
        });
        return None;
    }
    if let Some(missing) = missing {
        ui.weak(missing);
    }
    ui.horizontal(|ui| {
        let import = egui::Button::new(BTN_IMPORT);
        if ui.add_enabled(missing.is_none(), import).clicked() {
            choice = Some(Choice::Import);
        }
        if ui.button("Cancel").clicked() {
            choice = Some(Choice::Close);
        }
    });
    choice
}

fn show_notes(ui: &mut Ui, notes: &[String]) {
    ui.label(format!("Ignored or approximated ({}):", notes.len()));
    let row_height = ui.text_style_height(&egui::TextStyle::Body);
    egui::ScrollArea::both()
        .max_height(row_height * NOTE_ROWS)
        .min_scrolled_height(row_height * NOTE_ROWS)
        .show_rows(ui, row_height, notes.len(), |ui, rows| {
            for note in &notes[rows] {
                ui.add(egui::Label::new(note).extend());
            }
        });
}
