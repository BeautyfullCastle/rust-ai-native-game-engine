//! Toolbar, keys and drag lifetime of the 3D viewport handles. The maths is in
//! [`crate::viewport3d::gizmo`].

use super::*;
use crate::viewport3d::gizmo::{self, Anchors, Drag, Part, Pose, Subject, Tool, View};
use crate::viewport::AnchorGrab;

#[derive(Default)]
pub(super) struct State {
    tool: Tool,
    drag: Option<Active>,
    /// The released pose or anchors, shown until the host has confirmed them.
    released: Option<(Target, Subject)>,
    /// The joint anchor pressed last, which the move handles stay on.
    anchor: Option<(Target, AnchorGrab)>,
    /// A cancelled press must not turn into a picking click.
    swallow: bool,
}

struct Active {
    target: Target,
    drag: Drag,
    start: Subject,
    sent: Subject,
    /// The edit gesture opens with the first changed value, so a plain click leaves no trace.
    editing: bool,
}

impl State {
    pub(super) fn dragging(&self) -> bool {
        self.drag.is_some()
    }
}

const TOOLS: [(Tool, Key, &str, &str); 4] = [
    (Tool::None, Key::Q, "No handles", "Q"),
    (Tool::Move, Key::W, "Move tool", "W"),
    (Tool::Rotate, Key::E, "Rotate tool", "E"),
    (Tool::Scale, Key::R, "Scale tool", "R"),
];

impl EditorApp {
    /// The handle tool chosen in the 3D viewport.
    pub fn gizmo_tool(&self) -> Tool {
        self.ui.gizmo.tool
    }

    fn gizmo_editable(&self) -> bool {
        self.editor.mode() == Mode::Edit
            && self.editor.can_mutate()
            && self.editor.previewing().is_none()
            && self.editor.input_phase() == crate::editor::input::Phase::Off
            && self.editor.selected_guids().len() <= 1
            && self.ui.dialog.is_none()
    }

    /// What the handles of the selected entity move, if anything.
    pub fn gizmo_subject(&self) -> Option<Subject> {
        self.gizmo_selection().map(|(_, subject)| subject)
    }

    fn gizmo_selection(&self) -> Option<(Target, Subject)> {
        let inspect = self.editor.inspect()?;
        let target = inspect.target.clone();
        if let Some(pose) = Pose::read(&inspect.components) {
            return Some((target, Subject::Pose(pose)));
        }
        let entity = self.editor.entity_of(&target)?;
        let placed = self.editor.yard_frame().look.as_ref()?.joints.iter().find(|joint| joint.entity == entity)?;
        let chosen = self.ui.gizmo.anchor.as_ref().filter(|(of, _)| *of == target).map_or(AnchorGrab::A, |(_, grab)| *grab);
        let anchors = Anchors::read(&inspect.components, placed, chosen)?;
        Some((target, Subject::Anchors(anchors)))
    }

    pub(super) fn gizmo_toolbar(&mut self, ui: &mut Ui) {
        let selected = self.editor.selection().is_some();
        let subject = self.gizmo_subject();
        let editing = self.editor.mode() == Mode::Edit;
        for (tool, _, label, key) in TOOLS {
            let has_field = tool == Tool::None || !selected || subject.is_some_and(|subject| subject.supports(tool));
            let why = if !editing { "Handles work in Edit mode" } else { "The selected entity has no field for this tool" };
            let button = egui::Button::new(label).selected(self.ui.gizmo.tool == tool);
            if ui.add_enabled(editing && has_field, button).on_hover_text(format!("{label} ({key}). Hold Ctrl to snap.")).on_disabled_hover_text(why).clicked() {
                self.ui.gizmo.tool = tool;
            }
        }
    }

    fn gizmo_keys(&mut self, ui: &Ui, viewport: egui::Id) {
        let ctx = ui.ctx();
        let other_focus = ctx.memory(|m| m.focused().is_some_and(|id| id != viewport) || m.top_modal_layer().is_some());
        if !self.gizmo_editable() || other_focus || ctx.text_edit_focused() {
            return;
        }
        let pressed = ui.input(|i| TOOLS.iter().find(|(_, key, ..)| i.modifiers.is_none() && i.key_pressed(*key)).map(|(tool, ..)| *tool));
        if let Some(tool) = pressed {
            self.ui.gizmo.tool = tool;
        }
    }

    /// Ends a drag whose button is up: one undo step, or none when it ends where it started.
    pub(super) fn gizmo_release(&mut self) {
        self.ui.gizmo.swallow = false;
        let Some(active) = self.ui.gizmo.drag.take() else { return };
        if !active.editing {
            return;
        }
        if active.sent == active.start {
            self.editor.cancel_edit();
        } else {
            self.ui.gizmo.released = Some((active.target, active.sent));
        }
        self.editor.end_edit();
    }

    /// Drops a drag and rolls its edits back.
    pub(super) fn gizmo_cancel(&mut self, ctx: &egui::Context) {
        let Some(active) = self.ui.gizmo.drag.take() else { return };
        if active.editing {
            self.editor.cancel_edit();
            self.editor.end_edit();
        }
        self.ui.gizmo.swallow = true;
        ctx.stop_dragging();
    }

    /// Runs and paints the handles. Returns true when they own the primary pointer, so that the
    /// caller does not also pick or paint with it.
    pub(super) fn gizmo_viewport(&mut self, ui: &mut Ui, response: &egui::Response, camera: &orr_render::Camera3D, allowed: bool) -> bool {
        let view = View { camera, rect: response.rect, ppp: ui.ctx().pixels_per_point() };
        if self.ui.gizmo.drag.is_none() {
            self.gizmo_keys(ui, response.id);
        }
        let (down, pointer) = ui.input(|i| (i.pointer.primary_down(), i.pointer.latest_pos()));
        let usable = allowed && self.gizmo_editable();
        let mut owned = self.ui.gizmo.drag.is_some() || self.ui.gizmo.swallow;
        self.gizmo_advance(ui, &view, usable);
        if !down {
            self.gizmo_release();
        }

        if !self.editor.in_gesture() && !self.editor.inspect_stale() {
            self.ui.gizmo.released = None;
        }
        let shown = match &self.ui.gizmo.drag {
            Some(active) => Some((active.target.clone(), active.sent)),
            None => self.ui.gizmo.released.clone().filter(|(t, _)| self.editor.selection() == Some(t)).or_else(|| self.gizmo_selection()),
        };
        let Some((target, subject)) = shown.filter(|_| usable) else { return owned };
        let tool = self.ui.gizmo.tool;
        let handles = subject.handles(&view, tool);
        let under = |at: Option<egui::Pos2>| at.filter(|at| response.rect.contains(*at)).and_then(|at| gizmo::hit(&handles, at));

        // No wait for the host here: the shown pose is the newest one, and edit gestures queue.
        let (pressed, origin) = ui.input(|i| (i.focused && !i.key_pressed(Key::Escape) && i.pointer.primary_pressed(), i.pointer.press_origin()));
        if pressed && response.contains_pointer() {
            let start = under(origin).map(|part| (part, subject.pressed(part)));
            if let Some((drag, subject)) = start.and_then(|(part, subject)| Some((Drag::start(&view, part, subject.origin(), subject.axes(tool), origin?)?, subject))) {
                owned = true;
                if let Subject::Anchors(anchors) = subject {
                    self.ui.gizmo.anchor = Some((target.clone(), anchors.grab));
                }
                // A press and release in one frame is a click on the handle, not a drag.
                if down {
                    self.ui.gizmo.drag = Some(Active { target, drag, start: subject, sent: subject, editing: false });
                }
            }
        }
        owned |= response.clicked_by(PointerButton::Primary) && under(response.interact_pointer_pos()).is_some();

        let active = self.ui.gizmo.drag.as_ref().map(|active| active.drag.part);
        let hovered = response.contains_pointer().then(|| under(pointer)).flatten().filter(|_| active.is_none());
        gizmo::paint(&ui.painter().with_clip_rect(response.rect), &handles, |part| handle_color(part, active, hovered));
        owned
    }

    /// Cancels a drag that lost its ground, else applies the pointer to it.
    fn gizmo_advance(&mut self, ui: &Ui, view: &View<'_>, usable: bool) {
        let Some(active) = &self.ui.gizmo.drag else { return };
        let gone = self.editor.selection() != Some(&active.target) || self.editor.row_of(&active.target).is_none();
        let (lost, pointer, snap) = ui.input(|i| (!i.focused || i.key_pressed(Key::Escape), i.pointer.latest_pos(), i.modifiers.ctrl || i.modifiers.command));
        if lost || gone || !usable {
            self.gizmo_cancel(ui.ctx());
            return;
        }
        let (Some(active), Some(at)) = (self.ui.gizmo.drag.as_mut(), pointer) else { return };
        let next = active.start.apply(active.drag.delta(view, at, snap));
        let writes = next.writes(&active.sent);
        if writes.is_empty() {
            return;
        }
        if !active.editing {
            self.editor.begin_edit(match active.drag.part {
                _ if matches!(active.start, Subject::Anchors(_)) => "move joint anchor",
                Part::Axis(_) | Part::Plane(_) | Part::Spot(_) => "Move",
                Part::Ring(_) => "Rotate",
                Part::ScaleAxis(_) | Part::ScaleAll => "Scale",
            });
            active.editing = true;
        }
        active.sent = next;
        for (component, path, value) in writes {
            self.editor.set_field(&crate::editor::Owner::Component(component.into()), path, value);
        }
    }
}

fn handle_color(part: Part, active: Option<Part>, hovered: Option<Part>) -> Color32 {
    use crate::theme::gizmo as color;
    if Some(part) == active {
        color::ACTIVE
    } else if Some(part) == hovered {
        color::HOVER
    } else {
        match part {
            Part::Axis(n) | Part::Plane(n) | Part::Ring(n) | Part::ScaleAxis(n) => color::AXES[n],
            Part::ScaleAll | Part::Spot(_) => color::CENTER,
        }
    }
}
