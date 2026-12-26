//! The add menu of 3D bodies and the mass section of the Inspector.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use egui::{Id, Ui};
use orr_fp::{FPVec3, FP};
use orr_reflect::{FieldDesc, TypeDesc, Value};

use super::EditorApp;
use crate::editor::{Editor, MassState, Mode, NewBody};
use crate::inspector::{show_component, InspEvent};

/// How long a pressed add button waits for the entity rows of the current frame.
const ADD_WAIT: Duration = Duration::from_secs(2);

/// A pressed add button whose body has no place yet.
pub(super) struct WaitingBody {
    /// `None` is the one-click body.
    shape: Option<NewBody>,
    scene: u64,
    until: Instant,
}

pub(super) enum MassAction {
    Field(InspEvent),
    FromShape,
}

fn mass_desc() -> &'static TypeDesc {
    static DESC: OnceLock<TypeDesc> = OnceLock::new();
    DESC.get_or_init(|| {
        let field = TypeDesc::fixed().with_range_str("0.01..=10000");
        TypeDesc::structure(8, vec![FieldDesc::new("mass", 0, field).with_doc("Mass, stored as inv_mass. Inertia that matches the shape follows it.")])
    })
}

/// Drawn under the fields of a dynamic body in Edit mode.
pub(super) fn mass_section(ui: &mut Ui, base: Id, editor: &Editor, components: &[(String, Value)], out: &mut Vec<MassAction>) {
    if editor.mode() != Mode::Edit {
        return;
    }
    let Some(body) = editor.body_mass(components) else { return };
    ui.separator();
    let value = Value::Struct(vec![("mass".into(), Value::Fixed(body.mass))]);
    let mut events = Vec::new();
    show_component(ui, base.with("mass"), mass_desc(), &value, &mut events);
    out.extend(events.into_iter().map(MassAction::Field));
    let (note, button) = match body.state {
        MassState::Matches => return,
        // Mid drag the shape can be confirmed a frame before the inertia.
        _ if editor.in_gesture() => return,
        MassState::NoMass => ("This dynamic body has no mass.", "Set mass from shape"),
        MassState::Locked => ("Rotation is locked: inertia is 0.", "Set inertia from shape"),
        MassState::Differs => ("Inertia does not match the shape.", "Fix inertia"),
    };
    ui.colored_label(crate::theme::WARN, note);
    if ui.button(button).clicked() {
        out.push(MassAction::FromShape);
    }
}

impl EditorApp {
    /// The one-click body and the menu of other shapes, for scenes with 3D physics.
    pub(super) fn add_body_buttons(&mut self, ui: &mut Ui) {
        let game = self.editor.game();
        if !game.is_3d() || game.is_room() || game.is_navigation() || game.has_mesh_view() {
            return;
        }
        let edit = self.editor.mode() == Mode::Edit;
        let usual = if game.is_terrain() { "+ Terrain Sphere" } else { "+ 3D Box" };
        if ui.add_enabled(edit, egui::Button::new(usual)).clicked() {
            self.add_body(None);
        }
        let mut chosen = None;
        ui.add_enabled_ui(edit, |ui| {
            ui.menu_button("+ Shape", |ui| {
                for kind in NewBody::ALL {
                    if ui.button(kind.label()).clicked() {
                        chosen = Some(kind);
                        ui.close();
                    }
                }
            });
        });
        if chosen.is_some() {
            self.add_body(chosen);
        }
    }

    /// After any edit, also one of another client, the bodies of the scene are unknown for a few
    /// frames. A button pressed then waits for them instead of doing nothing.
    fn add_body(&mut self, shape: Option<NewBody>) {
        self.ui.waiting_bodies.push_back(WaitingBody { shape, scene: self.editor.scene_load_epoch(), until: Instant::now() + ADD_WAIT });
        self.add_waiting_bodies();
    }

    /// Adds the oldest waiting body once its place can be found. Each one changes the scene, so
    /// the next waits again. Call after the editor took in what the host said.
    pub(super) fn add_waiting_bodies(&mut self) {
        let Some(waiting) = self.ui.waiting_bodies.front() else { return };
        if self.editor.mode() != Mode::Edit || waiting.scene != self.editor.scene_load_epoch() {
            self.ui.waiting_bodies.clear();
        } else if self.editor.yard_rows_coherent() {
            let shape = waiting.shape;
            self.ui.waiting_bodies.pop_front();
            match shape {
                Some(kind) => {
                    let pos = self.spawn_place(kind.half_extents(), kind.is_static());
                    self.editor.spawn_shape(kind, pos);
                }
                // Both the box and the terrain sphere are a meter across.
                None => {
                    let pos = self.spawn_place(FPVec3::splat(FP::HALF), false);
                    self.editor.spawn_yard_body(pos);
                }
            }
        } else if Instant::now() >= waiting.until {
            self.ui.waiting_bodies.clear();
            self.editor.error("The scene did not update in time. Add the body again");
        }
    }

    pub(super) fn apply_mass_actions(&mut self, actions: Vec<MassAction>) {
        let Some(target) = self.editor.selection().cloned() else { return };
        for action in actions {
            let done = match action {
                MassAction::Field(InspEvent::Begin(_)) => {
                    self.editor.begin_edit("set mass");
                    false
                }
                MassAction::Field(InspEvent::Set { value: Value::Fixed(mass), .. }) => self.editor.set_body_mass(&target, mass),
                MassAction::Field(InspEvent::End) => {
                    self.editor.end_edit();
                    false
                }
                MassAction::Field(InspEvent::Error(message)) => {
                    self.editor.error(message);
                    false
                }
                MassAction::Field(_) => false,
                MassAction::FromShape => self.editor.set_inertia_from_shape(&target),
            };
            if done {
                self.ui.flow.clear_notice();
            }
        }
    }
}
