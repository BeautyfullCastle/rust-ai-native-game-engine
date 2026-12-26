//! A dropped `.glb`: one dialog, the import on a background thread, then the
//! model goes where it was dropped.

use std::path::PathBuf;

use egui::{Context, TextEdit, Ui};

use super::file_drop::{Place, Undo};
use super::glb_license::{license_fields, Choosing, Found};
use super::EditorApp;
use crate::asset_files::Job;
use crate::glb_import::{name_problem, package_name, remove, run, Imported, Request};
use crate::license_files::preselected;

const TITLE: &str = "Import model";
const LBL_NAME: &str = "Package name";
const LBL_REVIEWED: &str = "I have reviewed rights to distribute this content";
const BTN_IMPORT: &str = "Import and place";
const FIELD_WIDTH: f32 = 420.0;
/// Room left beside the dialog in a narrow window.
const MARGIN: f32 = 40.0;
const NOTE_ROWS: f32 = 10.0;

#[derive(Default)]
pub(in crate::app) struct State {
    pub(super) form: Option<Form>,
    pub(super) choosing: Option<Choosing>,
    /// Numbers the forms, so a late answer is not taken by another one.
    forms: u64,
}

pub(super) struct Form {
    pub(super) id: u64,
    pub(super) source: PathBuf,
    file: String,
    name: String,
    pub(super) license: String,
    pub(super) found: Found,
    pub(super) reviewed: bool,
    place: Place,
    root: PathBuf,
    /// The scene the drop was made on.
    epoch: u64,
    pub(super) stage: Stage,
    pub(super) error: Option<String>,
}

pub(super) enum Stage {
    Asking,
    Running(Job<Result<Imported, String>>),
    /// Placed, with what the conversion ignored or approximated.
    Notes(Vec<String>),
}

enum Choice {
    Import,
    ChooseLicense,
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
    pub(in crate::app) fn ask_glb_import(&mut self, source: PathBuf, place: Place, ctx: &Context) {
        let root = match self.models.drop_root(&self.editor) {
            Ok(root) => root,
            Err(error) => return self.editor.error(error),
        };
        let file = source.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let license = preselected(&source);
        self.ui.glb_import.forms += 1;
        self.ui.glb_import.form = Some(Form {
            id: self.ui.glb_import.forms,
            found: Found::look(source.clone(), root.clone(), ctx),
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
        self.finish_license_chooser();
        self.finish_glb_import(ctx);
        self.close_stale_glb_import();
        let can_choose = self.can_choose_license();
        let state = &mut self.ui.glb_import;
        let choosing = state.choosing.is_some();
        let Some(form) = &mut state.form else {
            return;
        };
        form.found.poll();
        let width = (ctx.content_rect().width() - MARGIN).min(FIELD_WIDTH);
        let mut choice = None;
        egui::Window::new(TITLE)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(width);
                choice = contents(ui, form, can_choose, choosing);
            });
        let running = matches!(form.stage, Stage::Running(_));
        if !running && ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            choice = Some(Choice::Close);
        }
        match choice {
            Some(Choice::Import) => self.start_glb_import(ctx),
            Some(Choice::ChooseLicense) => self.open_license_chooser(ctx),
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
        let before = self.import_hooks.before_import.clone();
        let work = move |_: &_| {
            before.iter().for_each(|before| before());
            run(&request)
        };
        let ctx = ctx.clone();
        let job = Job::spawn(work, move || ctx.request_repaint());
        // Each attempt needs its own acknowledgement.
        form.reviewed = false;
        match job {
            Ok(job) => (form.stage, form.error) = (Stage::Running(job), None),
            Err(error) => form.error = Some(error.to_string()),
        }
    }

    /// A question about a drop on a scene that is gone cannot be answered.
    fn close_stale_glb_import(&mut self) {
        let epoch = self.editor.scene_load_epoch();
        let asked = self.ui.glb_import.form.as_ref();
        if asked.is_some_and(|form| matches!(form.stage, Stage::Asking) && form.epoch != epoch) {
            self.ui.glb_import.form = None;
            self.editor.error("Model import closed: another scene was opened");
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
        let (root, package) = (form.root.clone(), imported.model.package.clone());
        let undo: Undo = imported
            .added
            .then(|| Box::new(move || remove(&root, &package)) as _);
        let stale = form.epoch != self.editor.scene_load_epoch();
        if stale {
            self.ui.glb_import.form = None;
            self.editor.error("Not imported: another scene was opened");
            return self.undo_install(undo);
        }
        if let Some(reason) = blocker {
            (form.stage, form.error) = (Stage::Asking, Some(format!("Not imported: {reason}.")));
            return self.undo_install(undo);
        }
        let name = if imported.added {
            form.file.clone()
        } else {
            format!("{} (already installed as {})", form.file, imported.model.package)
        };
        let place = form.place.clone();
        if imported.notes.is_empty() {
            self.ui.glb_import.form = None;
        } else {
            form.stage = Stage::Notes(imported.notes);
        }
        self.place_model(&name, place, imported.model, undo);
        self.ui.files.scan(ctx);
    }
}

fn contents(ui: &mut Ui, form: &mut Form, can_choose: bool, choosing: bool) -> Option<Choice> {
    ui.add(egui::Label::new(egui::RichText::new(&form.file).strong()).wrap());
    if let Stage::Notes(notes) = &form.stage {
        show_notes(ui, notes);
        return ui.button("Close").clicked().then_some(Choice::Close);
    }
    let idle = matches!(form.stage, Stage::Asking);
    let mut choice = None;
    ui.add_enabled_ui(idle && !choosing, |ui| {
        let label = ui.label(LBL_NAME);
        let name = TextEdit::singleline(&mut form.name).desired_width(ui.available_width());
        ui.add(name).labelled_by(label.id);
        if license_fields(ui, form, can_choose) {
            choice = Some(Choice::ChooseLicense);
        }
        ui.checkbox(&mut form.reviewed, LBL_REVIEWED);
    });
    let missing = name_problem(&form.name)
        .or(form.license.trim().is_empty().then_some("Choose the license file."))
        .or((idle && !form.reviewed).then_some("Tick the acknowledgement to import."));
    if let Some(error) = &form.error {
        ui.colored_label(crate::theme::WARN, error);
    }
    if !idle {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Importing and installing");
        });
        return None;
    }
    if choosing {
        ui.weak("Close the file dialog to go on.");
    } else if let Some(missing) = missing {
        ui.weak(missing);
    }
    ui.horizontal(|ui| {
        let import = egui::Button::new(BTN_IMPORT);
        if ui.add_enabled(missing.is_none() && !choosing, import).clicked() {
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
