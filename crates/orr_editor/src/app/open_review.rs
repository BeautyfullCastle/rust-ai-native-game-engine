//! Asks before a path dialog replaces a scene that has unsaved changes or open proposals.

use std::path::Path;

use egui::{Key, Ui};

use super::{Dialog, DialogKind, EditorApp};
use crate::editor::Mode;

const TITLE: &str = "Unsaved scene changes";
const LBL_SAVE: &str = "Save and open";
const LBL_DISCARD: &str = "Open without saving";
const LBL_CANCEL: &str = "Cancel";

#[derive(Default)]
pub(super) struct State {
    /// The open path dialog is showing this question in place of the path.
    pub(super) asking: bool,
    /// What the question is about, as the host answered.
    dirty: bool,
    proposals: usize,
    /// The user chose to lose the scene edits for the dialog accepted now.
    pub(super) discard: bool,
}

#[derive(Clone, Copy)]
enum Choice {
    Save,
    Discard,
    Cancel,
}

impl EditorApp {
    /// True when the accepted dialog must not open yet: the question is asked,
    /// or the host could not say whether there are edits.
    pub(super) fn hold_for_review(&mut self, kind: DialogKind) -> bool {
        match self.open_would_lose_edits(kind) {
            Ok(false) => false,
            Ok(true) => {
                self.ui.open_review.asking = true;
                true
            }
            Err(error) => {
                self.editor.error(error);
                true
            }
        }
    }

    /// Whether opening another scene now would lose edits. The host is asked,
    /// because the editor's copy of the flag can lag behind an edit.
    fn open_would_lose_edits(&mut self, kind: DialogKind) -> Result<bool, String> {
        // Outside plain editing the open itself is refused, so nothing is lost.
        if self.editor.mode() != Mode::Edit || self.editor.previewing().is_some() {
            return Ok(false);
        }
        let state = self
            .editor
            .host_call("sim.state", serde_json::Value::Null)
            .map_err(|error| format!("cannot ask for unsaved changes: {error}"))?;
        self.ui.open_review.dirty = state.get("dirty").and_then(serde_json::Value::as_bool) != Some(false);
        self.ui.open_review.proposals = 0;
        // Mesh workspace changes refuse open proposals on their own.
        if kind == DialogKind::Open {
            let open = self
                .editor
                .host_call("proposal.list", serde_json::Value::Null)
                .map_err(|error| format!("cannot ask for open proposals: {error}"))?;
            self.ui.open_review.proposals = open.get("proposals").and_then(serde_json::Value::as_array).map_or(0, Vec::len);
        }
        Ok(self.ui.open_review.dirty || self.ui.open_review.proposals > 0)
    }

    /// Draws the question for `dialog` and acts on the answer. Enter chooses
    /// nothing: no button has the focus.
    pub(super) fn show_open_review(&mut self, ctx: &egui::Context, dialog: Dialog) {
        match question(ctx, &dialog, &self.ui.open_review) {
            None => self.ui.dialog = Some(dialog),
            Some(choice) => {
                self.ui.open_review.asking = false;
                self.answer_open_review(choice, dialog);
                ctx.request_repaint();
            }
        }
    }

    /// Accepting the dialog again runs all its checks on the next frame.
    fn answer_open_review(&mut self, choice: Choice, dialog: Dialog) {
        match choice {
            Choice::Cancel => return,
            Choice::Discard => {
                self.ui.open_review.discard = true;
                self.ui.accept_dialog = true;
            }
            Choice::Save => self.save_before_open(),
        }
        self.ui.dialog = Some(dialog);
    }

    /// Accepts the dialog only when the scene was written.
    fn save_before_open(&mut self) {
        if self.editor.path().is_none() {
            self.editor
                .error("Not opened: this scene has no file yet. Use File > Save As first");
        } else if self.save() {
            // The question named the proposals; saving does not keep them.
            self.ui.open_review.discard = self.ui.open_review.proposals > 0;
            self.ui.accept_dialog = true;
        } else {
            let why = self.editor.status().map(|message| message.text.clone());
            self.editor.error(format!(
                "Not opened, the scene was not saved. {}",
                why.unwrap_or_default()
            ));
        }
    }

    /// Switches the mesh workspace; its own blockers then accept lost scene edits.
    #[cfg(feature = "mesh-navigation")]
    pub(super) fn switch_mesh_workspace_reviewed(
        &mut self,
        path: &Path,
        intent: crate::mesh_workspace::Intent,
        discard: bool,
    ) -> bool {
        self.ui.open_review.discard = discard;
        let switched = self.switch_mesh_workspace(path, intent);
        self.ui.open_review.discard = false;
        switched
    }
}

/// The answer given in this frame, if any.
fn question(ctx: &egui::Context, dialog: &Dialog, state: &State) -> Option<Choice> {
    let mut stays_open = true;
    let mut choice = None;
    egui::Window::new(TITLE)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .open(&mut stays_open)
        .show(ctx, |ui| choice = buttons(ui, dialog.text.trim(), state));
    if !stays_open || ctx.input(|input| input.key_pressed(Key::Escape)) {
        return Some(Choice::Cancel);
    }
    choice
}

fn buttons(ui: &mut Ui, target: &str, state: &State) -> Option<Choice> {
    let name = Path::new(target)
        .file_name()
        .map_or_else(|| target.into(), |name| name.to_string_lossy());
    if state.dirty {
        ui.label(format!(
            "The scene has unsaved changes. Opening {name} replaces it."
        ));
    }
    if state.proposals > 0 {
        ui.label(format!(
            "Opening {name} drops {} open proposal(s).",
            state.proposals
        ));
    }
    let mut choice = None;
    ui.horizontal(|ui| {
        for (label, value) in [
            (LBL_SAVE, Choice::Save),
            (LBL_DISCARD, Choice::Discard),
            (LBL_CANCEL, Choice::Cancel),
        ] {
            if ui.button(label).clicked() {
                choice = Some(value);
            }
        }
    });
    choice
}
