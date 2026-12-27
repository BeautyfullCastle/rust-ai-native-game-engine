//! Files dragged from the Files tab onto the plain 3D viewports.

use std::time::{Duration, Instant};

use egui::{Color32, DragAndDrop, Pos2, Rect, Ui};
use orr_render::Camera3D;

use super::files::FileDrag;
use super::EditorApp;
use crate::asset_files::{Kind, SceneUse};
use crate::editor::Mode;
use crate::game::EditorGame;
#[cfg(feature = "models")]
use crate::model::Target;
use crate::viewport3d::gizmo::View;

#[cfg(feature = "models")]
#[path = "file_drop_model.rs"]
mod model;
#[cfg(feature = "models")]
pub(super) use model::{Place, Undo};

const LABEL_OFFSET: egui::Vec2 = egui::vec2(16.0, 12.0);
const NOT_HERE: &str = "Drop it on the 3D viewport of a Yard3D or HullYard scene";
const UNFINISHED: &str = "The last drop is not finished yet";
const GLTF_REFUSED: &str =
    "Only a self-contained .glb can be imported here, not .gltf. Export the model as .glb";

/// How long a released model may wait for a scene that is being read again.
const ROWS_WAIT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct State {
    /// What a release at the pointer would do, in words.
    hint: Option<String>,
    held: Option<Held>,
    #[cfg(feature = "models")]
    model: model::State,
}

/// A model released while the objects of the scene were unknown.
struct Held {
    drag: FileDrag,
    at: Pos2,
    /// The view at the release, because the camera can move meanwhile.
    camera: Camera3D,
    rect: Rect,
    scene: u64,
    until: Instant,
}

enum Action {
    OpenScene,
    /// A scene of another game, which asks about a new window.
    OtherScene,
    #[cfg(feature = "models")]
    Model(Place, crate::model_panel::FileModel),
    #[cfg(feature = "package-manager")]
    Import(Place),
}

impl EditorApp {
    fn drop_blocker(&self) -> Option<&'static str> {
        #[cfg(feature = "package-manager")]
        if self.ui.glb_import.is_running() {
            return Some("A model import is running");
        } else if self.ui.glb_import.is_open() {
            return Some("Finish or cancel the model import first");
        }
        if self.ui.file_drop.held.is_some() {
            return Some(UNFINISHED);
        }
        #[cfg(feature = "models")]
        if self.ui.file_drop.model.is_pending() {
            return Some(UNFINISHED);
        }
        let asking = self.ui.dialog.is_some() || self.ui.other_game.is_some();
        let dialog = asking.then_some("Close the dialog first");
        self.edit_blocker().or(dialog)
    }

    /// Why a drop cannot edit the scene now.
    pub(super) fn edit_blocker(&self) -> Option<&'static str> {
        let editor = &self.editor;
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
            (Kind::Scene, _) => self.scene_action(drag),
            // An installed `.glb` was imported before, so it only needs a place.
            (Kind::Model, _) if drag.installed.is_some() => self.model_action(drag, view, at),
            (Kind::Model, "orrmodel") => self.model_action(drag, view, at),
            (Kind::Model, "glb") => self.import_action(view, at),
            (Kind::Model, "gltf") => Err(GLTF_REFUSED.into()),
            _ => Err("Only scenes, .glb and .orrmodel models can be dropped here".into()),
        }
    }

    fn scene_action(&self, drag: &FileDrag) -> Result<Action, String> {
        match self.scene_use(&drag.path) {
            Some(SceneUse::Elsewhere(_)) => Ok(Action::OtherScene),
            Some(SceneUse::Unreadable(error)) => Err(format!("Cannot be read: {error}")),
            Some(SceneUse::NotALevel(folder)) => Err(super::files::not_a_level(folder)),
            None | Some(SceneUse::Here) => match self.files_open_blocker() {
                Some(reason) => Err(reason.into()),
                None => Ok(Action::OpenScene),
            },
        }
    }

    #[cfg(feature = "package-manager")]
    fn import_action(&mut self, view: &View<'_>, at: Pos2) -> Result<Action, String> {
        self.models.can_bind(&self.editor)?;
        Ok(Action::Import(self.model_place(view, at)?))
    }

    #[cfg(not(feature = "package-manager"))]
    fn import_action(&mut self, _: &View<'_>, _: Pos2) -> Result<Action, String> {
        Err("This editor build cannot import models".into())
    }

    /// A `.glb`, or the license for the open import, dropped from outside the
    /// window, where the pointer is not known.
    #[cfg(feature = "package-manager")]
    pub(super) fn take_os_drops(&mut self, ctx: &egui::Context) {
        let paths: Vec<_> = ctx.input(|input| {
            let files = input.raw.dropped_files.iter();
            files.map(|file| file.path().to_path_buf()).collect()
        });
        let (models, others): (Vec<_>, Vec<_>) = paths.into_iter().partition(|path| {
            let extension = path.extension().unwrap_or_default();
            extension.eq_ignore_ascii_case("glb") || extension.eq_ignore_ascii_case("gltf")
        });
        let Some(path) = models.first() else {
            if !others.is_empty() {
                self.take_license_drop(&others);
            }
            return;
        };
        let refused = if models.len() > 1 {
            Some("Drop one .glb at a time")
        } else if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("glb")) {
            Some(GLTF_REFUSED)
        } else {
            self.drop_blocker()
        };
        if let Some(reason) = refused {
            return self.editor.error(reason);
        }
        match self.middle_of_view(ctx) {
            Some(place) => self.ask_glb_import(path.clone(), place, ctx),
            None => self.editor.error("Open a Yard3D or HullYard scene in the 3D viewport to import a model"),
        }
    }

    #[cfg(feature = "package-manager")]
    fn middle_of_view(&mut self, ctx: &egui::Context) -> Option<Place> {
        let rect = self.ui.viewport_rect?;
        let camera = self.editor.presentation_camera3d(self.ui.viewport_px).ok()?;
        let view = View {
            camera: &camera,
            rect,
            ppp: ctx.pixels_per_point(),
        };
        Some(self.floor_place(&view, rect.center()))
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
        self.finish_held_drop(ui.ctx());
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
        // After any edit, also one of another client, the objects are unknown for a few frames.
        let waits = drag.kind == Kind::Model
            && self.drop_blocker().is_none()
            && !self.editor.yard_rows_coherent();
        if ui.input(|i| i.pointer.primary_released()) {
            DragAndDrop::clear_payload(ui.ctx());
            if waits {
                self.ui.file_drop.held = Some(Held {
                    drag: (*drag).clone(),
                    at,
                    camera: *camera,
                    rect: response.rect,
                    scene: self.editor.scene_load_epoch(),
                    until: Instant::now() + ROWS_WAIT,
                });
                ui.ctx().request_repaint();
                return;
            }
            self.finish_release(&drag, action, ui.ctx());
            return;
        }
        let hint = match &action {
            Ok(Action::OpenScene) => "Release to open this scene".to_owned(),
            Ok(Action::OtherScene) => "Release to open this scene in a new window".to_owned(),
            #[cfg(feature = "models")]
            Ok(Action::Model(place, _)) => self.place_hint(ui, &view, place, false),
            #[cfg(feature = "package-manager")]
            Ok(Action::Import(place)) => self.place_hint(ui, &view, place, true),
            Err(reason) => reason.clone(),
        };
        self.ui.file_drop.hint = Some(hint);
    }

    /// Finishes a release that waited for the scene, with the checks made anew.
    fn finish_held_drop(&mut self, ctx: &egui::Context) {
        let Some(held) = self.ui.file_drop.held.take() else {
            return;
        };
        if held.scene != self.editor.scene_load_epoch() {
            let name = &held.drag.name;
            return self.editor.error(format!("{name}: another scene was opened"));
        }
        let waits = self.edit_blocker().is_none() && !self.editor.yard_rows_coherent();
        if waits && Instant::now() < held.until {
            self.ui.file_drop.held = Some(held);
            return ctx.request_repaint();
        }
        let view = View {
            camera: &held.camera,
            rect: held.rect,
            ppp: ctx.pixels_per_point(),
        };
        let action = self.drop_action(&held.drag, &view, held.at);
        self.finish_release(&held.drag, action, ctx);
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
            Ok(Action::OpenScene | Action::OtherScene) => {
                self.open_scene_file(drag.path.clone(), ctx)
            }
            #[cfg(feature = "models")]
            Ok(Action::Model(place, model)) => self.place_model(&drag.name, place, model, None),
            #[cfg(feature = "package-manager")]
            Ok(Action::Import(place)) => self.ask_glb_import(drag.path.clone(), place, ctx),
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
