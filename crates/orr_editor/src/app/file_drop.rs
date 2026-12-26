//! Files dragged from the Files tab onto the plain 3D viewports.

use egui::{Color32, DragAndDrop, Pos2, Ui};
use orr_render::Camera3D;

use super::files::FileDrag;
use super::EditorApp;
use crate::asset_files::Kind;
use crate::editor::Mode;
use crate::game::EditorGame;
#[cfg(feature = "models")]
use crate::model::Target;
use crate::viewport3d::gizmo::View;

#[cfg(feature = "models")]
#[path = "file_drop_model.rs"]
mod model;

const LABEL_OFFSET: egui::Vec2 = egui::vec2(16.0, 12.0);
const NOT_HERE: &str = "Drop it on the 3D viewport of a Yard3D or HullYard scene";

#[derive(Default)]
pub(super) struct State {
    /// What a release at the pointer would do, in words.
    hint: Option<String>,
    #[cfg(feature = "models")]
    model: model::State,
}

enum Action {
    OpenScene,
    #[cfg(feature = "models")]
    Connect(Target, crate::model_panel::FileModel),
    #[cfg(feature = "models")]
    Create([f32; 3], crate::model_panel::FileModel),
}

impl EditorApp {
    fn drop_blocker(&self) -> Option<&'static str> {
        let editor = &self.editor;
        #[cfg(feature = "models")]
        if self.ui.file_drop.model.is_pending() {
            return Some("The last drop is not finished yet");
        }
        if !editor.spec().is_local() || !editor.can_mutate() {
            Some("This host is remote or read-only")
        } else if editor.mode() != Mode::Edit {
            Some("Stop Play first")
        } else if editor.previewing().is_some() {
            Some("Close the proposal preview first")
        } else if editor.in_gesture() || self.ui.gizmo.dragging() {
            Some("Wait for the running edit to finish")
        } else if editor.history().in_tx || editor.sim().in_tx {
            Some("A transaction is open")
        } else if editor.batch_outcome_uncertain() {
            Some("An earlier edit is not confirmed")
        } else if self.ui.dialog.is_some() {
            Some("Close the dialog first")
        } else {
            None
        }
    }

    /// What a release at `at` does, or why it does nothing.
    fn drop_action(
        &mut self,
        drag: &FileDrag,
        view: &View<'_>,
        at: Pos2,
    ) -> Result<Action, String> {
        let plain = matches!(
            self.editor.game(),
            EditorGame::Yard3D | EditorGame::ViewYard3D | EditorGame::HullYard
        );
        if !plain {
            return Err(NOT_HERE.into());
        }
        if let Some(reason) = self.drop_blocker() {
            return Err(reason.into());
        }
        let extension = drag
            .path
            .extension()
            .and_then(|extension| extension.to_str());
        let extension = extension.unwrap_or_default().to_ascii_lowercase();
        match (drag.kind, extension.as_str()) {
            (Kind::Scene, _) => match self.files_open_blocker() {
                Some(reason) => Err(reason.into()),
                None => Ok(Action::OpenScene),
            },
            (Kind::Model, "orrmodel") => self.model_action(drag, view, at),
            (Kind::Model, "glb" | "gltf") => Err(
                "Not cooked. Import it first: File > Content packages > Import a raw GLB package"
                    .into(),
            ),
            _ => Err("Only scenes and cooked .orrmodel models can be dropped here".into()),
        }
    }

    #[cfg(not(feature = "models"))]
    fn model_action(&mut self, _: &FileDrag, _: &View<'_>, _: Pos2) -> Result<Action, String> {
        Err("This editor build has no model support".into())
    }

    pub(super) fn file_drop_viewport(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        camera: &Camera3D,
    ) {
        let Some(drag) = DragAndDrop::payload::<FileDrag>(ui.ctx()) else {
            return;
        };
        let Some(at) = ui.input(|i| i.pointer.latest_pos()) else {
            return;
        };
        if !response.contains_pointer() {
            return;
        }
        let view = View {
            camera,
            rect: response.rect,
            ppp: ui.ctx().pixels_per_point(),
        };
        let action = self.drop_action(&drag, &view, at);
        if ui.input(|i| i.pointer.primary_released()) {
            DragAndDrop::clear_payload(ui.ctx());
            self.finish_release(&drag, action, ui.ctx());
            return;
        }
        let hint = match &action {
            Ok(Action::OpenScene) => "Release to open this scene".to_owned(),
            #[cfg(feature = "models")]
            Ok(Action::Connect(target, _)) => {
                self.outline_target(ui, &view, target);
                format!("Release to connect to {}", self.target_label(target))
            }
            #[cfg(feature = "models")]
            Ok(Action::Create(point, _)) => {
                model::mark_point(ui, &view, *point);
                "Release to add a box with this model here".to_owned()
            }
            Err(reason) => reason.clone(),
        };
        self.ui.file_drop.hint = Some(hint);
    }

    fn finish_release(
        &mut self,
        drag: &FileDrag,
        action: Result<Action, String>,
        ctx: &egui::Context,
    ) {
        if !self.file_is_listed(&drag.path) {
            self.editor.error(format!(
                "{} is gone or changed. Press Refresh files.",
                drag.name
            ));
            return;
        }
        match action {
            Err(reason) => self.editor.error(format!("{}: {reason}", drag.name)),
            Ok(Action::OpenScene) => self.open_scene_file(drag.path.clone(), ctx),
            #[cfg(feature = "models")]
            Ok(Action::Connect(target, model)) => self.connect_dropped(&drag.name, target, model),
            #[cfg(feature = "models")]
            Ok(Action::Create(point, model)) => self.create_dropped(&drag.name, point, model),
        }
    }

    /// The name of the dragged file and what a release would do, next to the pointer.
    pub(super) fn file_drag_label(&mut self, ctx: &egui::Context) {
        let hint = self.ui.file_drop.hint.take();
        let Some(drag) = DragAndDrop::payload::<FileDrag>(ctx) else {
            #[cfg(feature = "models")]
            self.ui.file_drop.model.forget();
            return;
        };
        let Some(at) = ctx.input(|i| i.pointer.latest_pos()) else {
            return;
        };
        egui::Area::new(egui::Id::new("file_drag_label"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .constrain_to(ctx.content_rect())
            .fixed_pos(at + LABEL_OFFSET)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(320.0);
                    ui.strong(&drag.name);
                    ui.colored_label(Color32::WHITE, hint.as_deref().unwrap_or(NOT_HERE));
                });
            });
        ctx.request_repaint();
    }
}
