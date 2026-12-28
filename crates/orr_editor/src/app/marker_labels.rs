//! What a person needs to read the 2D view of a connected game: whose marker is whose, and that a
//! marker is not the game's own picture.

use egui::{Align2, Color32, FontId, Rect, Ui};

use super::EditorApp;

/// Above this many names on screen they cover the markers.
const NAME_LIMIT: usize = 200;
const COLLIDER_NOTE: &str = "Colliders and joints of orr_physics, and markers for other positions. The game's own window shows its picture.";
const NOTE: &str = "Markers show positions. The game's own window shows its picture.";

impl EditorApp {
    pub(super) fn marker_labels(&self, ui: &Ui, rect: Rect, px: (u32, u32)) {
        if !self.editor.draws_markers() {
            return;
        }
        let painter = ui.painter().with_clip_rect(rect);
        let ppp = ui.ctx().pixels_per_point();
        let seen = self.editor.marker_names().filter_map(|(world, name)| {
            let at = self.editor.camera.world_to_screen(world, px);
            let at = rect.min + egui::vec2(at[0], at[1]) / ppp;
            rect.contains(at).then_some((at, name))
        });
        let seen: Vec<_> = seen.take(NAME_LIMIT + 1).collect();
        if seen.len() <= NAME_LIMIT {
            for (at, name) in seen {
                painter.text(at + egui::vec2(12.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(12.0), Color32::from_gray(210));
            }
        }
        let note = if self.editor.draws_colliders() { COLLIDER_NOTE } else { NOTE };
        painter.text(rect.left_bottom() + egui::vec2(8.0, -6.0), Align2::LEFT_BOTTOM, note, FontId::proportional(12.0), Color32::from_gray(150));
    }
}
