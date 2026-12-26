//! The add menu of 3D bodies and the mass section of the Inspector.

use std::sync::OnceLock;

use egui::{Id, Ui};
use orr_fp::{FPVec3, FP};
use orr_reflect::{FieldDesc, TypeDesc, Value};

use super::EditorApp;
use crate::editor::{Editor, MassState, Mode, NewBody};
use crate::inspector::{show_component, InspEvent};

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
            // Both the box and the terrain sphere are a meter across.
            if let Some(pos) = self.spawn_place(FPVec3::splat(FP::HALF), false) {
                self.editor.spawn_yard_body(pos);
            }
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
        if let Some(kind) = chosen {
            if let Some(pos) = self.spawn_place(kind.half_extents(), kind.is_static()) {
                self.editor.spawn_shape(kind, pos);
            }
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
