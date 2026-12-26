//! A scene of another game: a question, then a new editor window. This window
//! and its unsaved edits are not touched.

use std::ffi::OsString;
use std::path::Path;

use egui::Context;

use super::EditorApp;
use crate::asset_files::window_args;
use crate::game::EditorGame;

const TITLE: &str = "Scene of another game";
const BTN_OPEN: &str = "Open in new window";

pub(in crate::app) struct Question {
    file: String,
    text: String,
    /// None when no window can be started for it.
    args: Option<Vec<OsString>>,
}

impl EditorApp {
    pub(in crate::app) fn ask_other_game(&mut self, scene: &Path, game: EditorGame) {
        let file = scene.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let (text, args) = match window_args(game, scene) {
            Ok(args) => {
                let here = self.editor.game();
                let why = if game == here {
                    format!("This {} window stays on the scene it started with.", here.name())
                } else {
                    let (theirs, ours) = (game.name(), here.name());
                    format!("It is a scene of {theirs}. This window runs {ours}.")
                };
                let text = format!(
                    "{file}: {why} Open it in a new editor window? \
                     This window and its unsaved edits stay as they are."
                );
                (text, Some(args))
            }
            Err(reason) => (format!("{file}: {reason}"), None),
        };
        self.ui.other_game = Some(Question { file, text, args });
    }

    pub(in crate::app) fn other_game_dialog(&mut self, ctx: &Context) {
        let Some(question) = &self.ui.other_game else {
            return;
        };
        let mut open = false;
        let mut close = ctx.input(|input| input.key_pressed(egui::Key::Escape));
        egui::Window::new(TITLE)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.label(&question.text);
                ui.horizontal(|ui| {
                    if question.args.is_some() {
                        open = ui.button(BTN_OPEN).clicked();
                        close |= ui.button("Cancel").clicked();
                    } else {
                        close |= ui.button("Close").clicked();
                    }
                });
            });
        if open {
            self.start_window();
        }
        if open || close {
            self.ui.other_game = None;
        }
    }

    fn start_window(&mut self) {
        let Some(Question { file, args: Some(args), .. }) = &self.ui.other_game else {
            return;
        };
        let started = std::env::current_exe()
            .and_then(|editor| std::process::Command::new(editor).args(args).spawn());
        match started {
            Ok(_) => self.editor.info(format!("Started a new editor window for {file}")),
            Err(error) => self.editor.error(format!("cannot start a new editor window: {error}")),
        }
    }
}
