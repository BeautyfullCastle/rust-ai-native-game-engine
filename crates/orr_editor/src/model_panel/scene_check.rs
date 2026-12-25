//! The scene check behind the views of the model panel.
//!
//! [`ModelPanel::scene_matches`] resolves four paths on the file system. Views ask several times
//! per frame, so they reuse an answer while the paths it was asked about stay the same.
use super::{Bindings, ModelPanel};
use crate::editor::Editor;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// How long an answer stands. A rename outside the editor shows in views after at most this long.
const RECHECK: Duration = Duration::from_millis(250);

pub(super) struct SceneCheck {
    base: PathBuf,
    hint: String,
    local: PathBuf,
    reported: String,
    answer: bool,
    asked: Instant,
}

impl SceneCheck {
    fn answers(&self, bindings: &Bindings, local: &Path, reported: &str) -> bool {
        self.base == bindings.base()
            && self.hint == bindings.document().scene
            && self.local == local
            && self.reported == reported
            && self.asked.elapsed() < RECHECK
    }
}

impl ModelPanel {
    /// [`ModelPanel::scene_matches`] for drawing. Actions that change anything ask the file system.
    pub(crate) fn scene_matches_in_view(&self, editor: &Editor) -> bool {
        let Some((bindings, local, reported)) = self.scene_paths(editor) else {
            return false;
        };
        if let Some(check) = self.scene_check.borrow().as_ref() {
            if check.answers(bindings, local, reported) {
                return check.answer;
            }
        }
        self.ask_scene(bindings, local, reported)
    }

    /// Asks the file system and keeps the answer for the views.
    pub(super) fn ask_scene(&self, bindings: &Bindings, local: &Path, reported: &str) -> bool {
        let answer = bindings.matches_scene_paths(local, reported);
        *self.scene_check.borrow_mut() = Some(SceneCheck {
            base: bindings.base().to_path_buf(),
            hint: bindings.document().scene.clone(),
            local: local.to_path_buf(),
            reported: reported.to_owned(),
            answer,
            asked: Instant::now(),
        });
        answer
    }
}
