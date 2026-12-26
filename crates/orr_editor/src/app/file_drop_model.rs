//! What a dropped model does: connect to a body, or make a new box first.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{Pos2, Ui};
use orr_fp::FPVec3;
use orr_render::Camera3D;

use super::{Action, EditorApp, FileDrag, Mode, Target, View};
use crate::editor::fp_of_f64;
use crate::model_panel::FileModel;
use crate::viewport3d::Hit;
use crate::viewport3d::PLANE_HALF;

/// How far in front of the camera a box goes when the ray meets no ground.
const FRONT_DISTANCE: f32 = 10.0;
/// Half the height of the "+ 3D Box" box, so that it rests on the ground.
const BOX_HALF: f32 = 0.5;
/// Ground points further than this are too near the horizon to be meant.
const GROUND_REACH: f32 = 200.0;
/// How long a new box may take to show up in the host's rows.
const ROWS_WAIT: Duration = Duration::from_secs(5);
const MARK_RADIUS: f32 = 9.0;
const MARK_ARM: f32 = 14.0;

/// Where a dropped model goes.
#[derive(Clone, Debug)]
pub(in crate::app) enum Place {
    Object(Target),
    /// The center of a new box.
    Floor([f32; 3]),
}

/// Takes back an install when the model it added cannot be connected.
pub(in crate::app) type Undo = Option<Box<dyn FnOnce() -> Result<(), String>>>;

#[derive(Default)]
pub(super) struct State {
    /// The package asset of the dragged model, found once per drag.
    found: Option<(PathBuf, Result<FileModel, String>)>,
    pending: Option<Pending>,
}

impl State {
    pub(super) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn forget(&mut self) {
        self.found = None;
    }
}

/// A new box that waits for the host's rows before it can get its model.
struct Pending {
    guid: orr_reflect::Guid,
    name: String,
    model: FileModel,
    /// The drop opened the bindings, so a failure closes them again.
    opened: bool,
    undo: Undo,
    epoch: u64,
    until: Instant,
}

impl EditorApp {
    pub(super) fn model_action(
        &mut self,
        drag: &FileDrag,
        view: &View<'_>,
        at: Pos2,
    ) -> Result<Action, String> {
        let model = match &drag.installed {
            Some(installed) => {
                self.models.can_bind(&self.editor)?;
                installed.clone()
            }
            None => self.found_model(drag)?,
        };
        Ok(Action::Model(self.model_place(view, at)?, model))
    }

    pub(super) fn model_place(&mut self, view: &View<'_>, at: Pos2) -> Result<Place, String> {
        if !self.editor.yard_rows_coherent() {
            return Err("Wait for the scene to update".into());
        }
        Ok(match self.hit(view, at) {
            Some(hit) if !hit.floor => Place::Object(hit.target),
            _ => self.floor_place(view, at),
        })
    }

    /// A new box at `at`, also when an object is in front.
    pub(super) fn floor_place(&mut self, view: &View<'_>, at: Pos2) -> Place {
        let floor = self.hit(view, at).filter(|hit| hit.floor);
        let distance = floor.map(|hit| hit.distance);
        Place::Floor(box_center(view.camera, pixel(view, at), self.ui.viewport_px, distance))
    }

    fn hit(&mut self, view: &View<'_>, at: Pos2) -> Option<Hit> {
        let size = self.ui.viewport_px;
        self.editor
            .yard_frame()
            .cast(view.camera, pixel(view, at), size, self.editor.rows())
    }

    pub(super) fn place_hint(&self, ui: &Ui, view: &View<'_>, place: &Place, import: bool) -> String {
        match place {
            Place::Object(target) => {
                self.outline_target(ui, view, target);
                let verb = if import { "import" } else { "connect" };
                format!("Release to {verb} to {}", self.target_label(target))
            }
            Place::Floor(point) => {
                mark_point(ui, view, *point);
                if import {
                    "Release to import this model into a new box here".to_owned()
                } else {
                    "Release to add a box with this model here".to_owned()
                }
            }
        }
    }

    pub(in crate::app) fn place_model(
        &mut self,
        name: &str,
        place: Place,
        model: FileModel,
        undo: Undo,
    ) {
        match place {
            Place::Object(target) => self.connect_dropped(name, target, model, undo),
            Place::Floor(point) => self.create_dropped(name, point, model, undo),
        }
    }

    /// The model did not reach the scene, so an install made for it goes too.
    pub(in crate::app) fn undo_install(&mut self, undo: Undo) {
        if let Some(Err(error)) = undo.map(|undo| undo()) {
            self.editor.error(format!("The new package stays installed: {error}"));
        }
    }

    fn found_model(&mut self, drag: &FileDrag) -> Result<FileModel, String> {
        if let Some((path, found)) = &self.ui.file_drop.model.found {
            if *path == drag.path {
                return found.clone();
            }
        }
        let found = self.models.file_model(&self.editor, &drag.path);
        self.ui.file_drop.model.found = Some((drag.path.clone(), found.clone()));
        found
    }

    fn connect_dropped(&mut self, name: &str, target: Target, model: FileModel, undo: Undo) {
        let Target::Guid(guid) = target else {
            self.editor.error("This object has no persistent id");
            return self.undo_install(undo);
        };
        let connected = match self.models.open_for_drop(&self.editor) {
            Ok(opened) => self.connect_model(name, guid, &model, opened),
            Err(error) => {
                self.editor.error(format!("{name}: {error}"));
                false
            }
        };
        if !connected {
            self.undo_install(undo);
        }
    }

    /// False when the model was refused.
    fn connect_model(
        &mut self,
        name: &str,
        guid: orr_reflect::Guid,
        model: &FileModel,
        opened: bool,
    ) -> bool {
        let target = Target::Guid(guid.clone());
        let label = self.target_label(&target);
        if let Err(error) = self.models.connect_file(&self.editor, guid, model) {
            if opened {
                self.models.close_after_drop();
            }
            self.editor.error(format!("{name}: {error}"));
            return false;
        }
        self.editor.select(Some(target));
        self.editor.info(format!(
            "Connected {name} to {label}. Use Save model bindings to keep it."
        ));
        true
    }

    fn create_dropped(&mut self, name: &str, point: [f32; 3], model: FileModel, undo: Undo) {
        let [x, y, z] = point.map(|value| fp_of_f64(f64::from(value)));
        let (Some(x), Some(y), Some(z)) = (x, y, z) else {
            self.editor.error("The drop point is out of range");
            return self.undo_install(undo);
        };
        let opened = match self.models.open_for_drop(&self.editor) {
            Ok(opened) => opened,
            Err(error) => {
                self.editor.error(format!("{name}: {error}"));
                return self.undo_install(undo);
            }
        };
        let spawned = self.editor.spawn_yard_body(FPVec3::new(x, y, z));
        match self.editor.selection() {
            Some(Target::Guid(guid)) if spawned => {
                self.ui.file_drop.model.pending = Some(Pending {
                    guid: guid.clone(),
                    name: name.to_owned(),
                    model,
                    opened,
                    undo,
                    epoch: self.editor.scene_load_epoch(),
                    until: Instant::now() + ROWS_WAIT,
                });
            }
            _ => {
                if opened {
                    self.models.close_after_drop();
                }
                self.undo_install(undo);
            }
        }
    }

    /// Connects the model of a new box once the host's rows name it.
    pub(in crate::app) fn finish_file_drop(&mut self) {
        let Some(pending) = &self.ui.file_drop.model.pending else {
            return;
        };
        let same_scene =
            pending.epoch == self.editor.scene_load_epoch() && self.editor.mode() == Mode::Edit;
        let named = self.editor.yard_rows_coherent()
            && self
                .editor
                .rows()
                .iter()
                .any(|row| row.guid.as_ref() == Some(&pending.guid));
        if same_scene && !named && Instant::now() < pending.until {
            return;
        }
        let Some(pending) = self.ui.file_drop.model.pending.take() else {
            return;
        };
        if !same_scene || !named {
            if pending.opened {
                self.models.close_after_drop();
            }
            self.editor
                .error(format!("{} was not connected to the new box", pending.name));
            return self.undo_install(pending.undo);
        }
        let Pending { guid, name, model, opened, undo, .. } = pending;
        if !self.connect_model(&name, guid.clone(), &model, opened) {
            // Undo could take back an edit made after the box.
            self.editor.select(Some(Target::Guid(guid)));
            self.editor.delete_selected();
            self.undo_install(undo);
        }
    }

    fn target_label(&self, target: &Target) -> String {
        let row = self
            .editor
            .rows()
            .iter()
            .find(|row| row.target() == *target);
        row.map_or_else(|| "this object".to_owned(), |row| row.label())
    }

    fn outline_target(&self, ui: &Ui, view: &View<'_>, target: &Target) {
        let row = self
            .editor
            .rows()
            .iter()
            .find(|row| row.target() == *target);
        let items = &self.editor.yard_frame().items;
        let item = row.and_then(|row| items.iter().find(|item| item.entity == row.entity));
        let painter = ui.painter().with_clip_rect(view.rect);
        for (a, b) in item
            .and_then(orr_sample::wire::segments)
            .into_iter()
            .flatten()
        {
            if let (Some(a), Some(b)) = (view.project(a), view.project(b)) {
                painter.line_segment([a, b], egui::Stroke::new(3.0, crate::theme::INFO));
            }
        }
    }
}

fn pixel(view: &View<'_>, at: Pos2) -> [f32; 2] {
    let pixel = (at - view.rect.min) * view.ppp;
    [pixel.x, pixel.y]
}

/// Where a new box goes: on the floor that was hit, else on the plane y = 0, else in front.
fn box_center(
    camera: &Camera3D,
    pixel: [f32; 2],
    size: (u32, u32),
    floor: Option<f32>,
) -> [f32; 3] {
    let (origin, direction) = camera.screen_ray(pixel, size);
    let along = |distance: f32| std::array::from_fn(|i| origin[i] + direction[i] * distance);
    let lifted = |[x, y, z]: [f32; 3]| [x, y + BOX_HALF, z];
    if let Some(distance) = floor {
        // The ray meets the upper face of the thickness a plane is picked with.
        let [x, y, z] = along(distance);
        return lifted([x, y - PLANE_HALF, z]);
    }
    camera
        .screen_to_plane_y(pixel, size, 0.0)
        .filter(|point| (0..3).all(|i| (point[i] - origin[i]).abs() < GROUND_REACH))
        .map_or_else(|| along(FRONT_DISTANCE), lifted)
}

fn mark_point(ui: &Ui, view: &View<'_>, point: [f32; 3]) {
    let Some(at) = view.project(point) else {
        return;
    };
    let painter = ui.painter().with_clip_rect(view.rect);
    let stroke = egui::Stroke::new(2.0, crate::theme::INFO);
    painter.circle_stroke(at, MARK_RADIUS, stroke);
    for arm in [egui::vec2(MARK_ARM, 0.0), egui::vec2(0.0, MARK_ARM)] {
        painter.line_segment([at - arm, at + arm], stroke);
    }
}
