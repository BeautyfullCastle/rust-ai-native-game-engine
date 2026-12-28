//! The viewport: what the editor draws for a frame, picking, and the GPU side.
//!
//! The editor sees the simulation only through the bridge: the frames it
//! draws are snapshots the host published, read through the game's view
//! mapping (`orr_sample::physics_view::body_views`), never a document or a
//! play session of its own.
//!
//! - [`build_list`] turns the bodies of the frame on screen (the scene's
//!   preview frame in edit mode, the live frame in play mode) into an
//!   `orr_render::RenderList`: grid, bodies (same colors and shapes as the
//!   sample), collider outlines and the selection highlight. Pure data, no GPU.
//! - [`pick`] finds the body under a world point.
//! - [`ViewportGpu`] draws a list into an offscreen texture with
//!   `orr_render`; [`GpuViewport`] shares that texture with egui as a native
//!   texture on eframe's own wgpu device.
//!
//! View layer: floats are fine here.

use std::collections::BTreeMap;

use orr_ecs::Entity;
use orr_reflect::Guid;
use orr_render::orr_rhi::{Rhi, TextureFormat, Wgpu};
use orr_render::{instance_of, Camera, OffscreenTarget, RenderList, Renderer};
use orr_sample::editor_view::{Drawable, Outline};
use orr_sample::physics_view::JointView;
use orr_view::{RenderItem, Transform2, Vec2};

use crate::model::{EntityRow, Summary};

/// Selection outline color.
pub const HIGHLIGHT: [f32; 4] = [1.0, 0.85, 0.2, 1.0];
/// Collider outline color (translucent white).
pub const OUTLINE: [f32; 4] = [1.0, 1.0, 1.0, 0.35];
/// Outline of an entity a previewed proposal changes.
pub const PREVIEW_CHANGED: [f32; 4] = [0.25, 0.85, 1.0, 1.0];
/// Outline of an entity a previewed proposal adds.
pub const PREVIEW_ADDED: [f32; 4] = [0.4, 1.0, 0.45, 1.0];
/// Ghost of an entity a previewed proposal removes, or of where a changed one was.
pub const PREVIEW_GHOST: [f32; 4] = [0.75, 0.75, 0.9, 0.5];
/// Pulse around an entity an agent just edited.
pub const PULSE: [f32; 4] = [1.0, 0.4, 0.9, 1.0];
/// How long an agent edit pulses, in seconds.
pub const PULSE_SECONDS: f64 = 1.5;
const GRID_MINOR: [f32; 4] = [0.085, 0.085, 0.13, 1.0];
const GRID_MAJOR: [f32; 4] = [0.13, 0.13, 0.2, 1.0];
const AXIS_X: [f32; 4] = [0.45, 0.16, 0.16, 1.0];
const AXIS_Y: [f32; 4] = [0.16, 0.42, 0.2, 1.0];

/// The format of the offscreen target: sRGB, like a window surface.
pub const TARGET_FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;

/// Bodies drawn with collider outlines up to this many; above it the
/// outlines are skipped to keep the frame cheap.
const OUTLINE_LIMIT: usize = 4000;

/// Grid lines as thin quads (drawn under the bodies).
fn add_grid(list: &mut RenderList, camera: &Camera, vp: (u32, u32)) {
    let ppu = camera.pixels_per_unit(vp.0, vp.1);
    let a = camera.screen_to_world([0.0, 0.0], vp);
    let b = camera.screen_to_world([vp.0 as f32, vp.1 as f32], vp);
    let (x0, x1) = (a[0].min(b[0]), a[0].max(b[0]));
    let (y0, y1) = (a[1].min(b[1]), a[1].max(b[1]));
    let mut step = 1.0f32;
    while step * ppu < 10.0 && step < 1.0e6 {
        step *= 5.0;
    }
    let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    let (hx, hy) = ((x1 - x0) * 0.5 + step, (y1 - y0) * 0.5 + step);
    let mut lines = 0;
    let vertical = |list: &mut RenderList, x: f32, color: [f32; 4], px: f32| {
        list.quad([x, cy], [px * 0.5 / ppu, hy], 0.0, color);
    };
    let mut i = (x0 / step).floor() as i64;
    while (i as f32) * step <= x1 && lines < 600 {
        let x = i as f32 * step;
        let major = i % 5 == 0;
        vertical(list, x, if major { GRID_MAJOR } else { GRID_MINOR }, if major { 1.5 } else { 1.0 });
        i += 1;
        lines += 1;
    }
    let mut j = (y0 / step).floor() as i64;
    while (j as f32) * step <= y1 && lines < 1200 {
        let y = j as f32 * step;
        let major = j % 5 == 0;
        let px = if major { 1.5 } else { 1.0 };
        list.quad([cx, y], [hx, px * 0.5 / ppu], 0.0, if major { GRID_MAJOR } else { GRID_MINOR });
        j += 1;
        lines += 1;
    }
    // Axes on top of the grid.
    let px = 2.0 / ppu;
    if x0 <= 0.0 && x1 >= 0.0 {
        list.quad([0.0, cy], [px * 0.5, hy], 0.0, AXIS_Y);
    }
    if y0 <= 0.0 && y1 >= 0.0 {
        list.quad([cx, 0.0], [hx, px * 0.5], 0.0, AXIS_X);
    }
}

fn rot(v: [f32; 2], angle: f32) -> [f32; 2] {
    let (s, c) = angle.sin_cos();
    [c * v[0] - s * v[1], s * v[0] + c * v[1]]
}

/// Outline of a collider shape at a body pose.
fn shape_outline(list: &mut RenderList, pos: [f32; 2], angle: f32, shape: &Outline, width: f32, color: [f32; 4]) {
    match shape {
        Outline::Circle { radius } => {
            list.circle_outline(pos, *radius, 28, width, color);
            let tip = rot([*radius, 0.0], angle);
            list.line(pos, [pos[0] + tip[0], pos[1] + tip[1]], width, color);
        }
        Outline::Capsule { a, b, radius } => {
            let mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let m = rot(mid, angle);
            list.capsule_outline([pos[0] + m[0], pos[1] + m[1]], dx.hypot(dy) * 0.5, *radius, angle + dy.atan2(dx), 24, width, color);
        }
        Outline::Polygon(verts) => {
            let pts: Vec<[f32; 2]> = verts
                .iter()
                .map(|&v| {
                    let r = rot(v, angle);
                    [pos[0] + r[0], pos[1] + r[1]]
                })
                .collect();
            list.polyline(&pts, true, width, color);
        }
    }
}

/// Builds the render list of the bodies of a frame. `vp` is the viewport in
/// pixels (for the grid). `selected` is the frame entity to highlight.
pub fn build_list(bodies: &[Drawable], selected: Option<Entity>, camera: &Camera, vp: (u32, u32)) -> RenderList {
    let mut list = RenderList::new();
    add_grid(&mut list, camera, vp);
    let mut chosen: Option<&Drawable> = None;
    for b in bodies {
        let item = RenderItem { entity: b.entity, transform: Transform2::new(Vec2::new(b.pos[0], b.pos[1]), b.angle + b.turn), style: b.style };
        list.shapes.push(instance_of(&item));
        if selected == Some(b.entity) {
            chosen = Some(b);
        }
    }
    if bodies.len() <= OUTLINE_LIMIT {
        for b in bodies.iter().filter(|b| selected != Some(b.entity)) {
            shape_outline(&mut list, b.pos, b.angle, &b.outline, 1.0, OUTLINE);
        }
    }
    if let Some(b) = chosen {
        shape_outline(&mut list, b.pos, b.angle, &b.outline, 3.0, HIGHLIGHT);
        list.cross(b.pos, 4.0 / camera.pixels_per_unit(vp.0, vp.1), 2.0, HIGHLIGHT);
    }
    list
}

/// Joint marker color: the line between the anchors and the cross on the first one.
pub const JOINT_COLOR: [f32; 4] = [0.2, 0.9, 1.0, 1.0];
/// Color of the slide axis of a prismatic joint.
pub const JOINT_AXIS_COLOR: [f32; 4] = [1.0, 0.5, 0.1, 1.0];
const JOINT_WIDTH: f32 = 1.5;
const JOINT_WIDTH_SELECTED: f32 = 3.0;
/// Half size of the cross on the first anchor, in pixels.
const JOINT_CROSS_PX: f32 = 5.0;
/// Half length of the axis line, in world units.
const JOINT_AXIS_HALF: f32 = 0.6;

/// Adds the joint markers on top of the lines of a list: a line between the anchors, a cross on
/// the first anchor and, for a prismatic joint, a line along the slide axis. The selected joint
/// is drawn wider. Markers are only lines, so they never take part in picking.
pub fn add_joints(list: &mut RenderList, joints: &[JointView], selected: Option<Entity>, camera: &Camera, vp: (u32, u32)) {
    for joint in joints {
        let width = if selected == Some(joint.entity) { JOINT_WIDTH_SELECTED } else { JOINT_WIDTH };
        joint_marker(list, joint, width, JOINT_COLOR, JOINT_AXIS_COLOR, camera, vp);
    }
}

fn joint_marker(list: &mut RenderList, joint: &JointView, width: f32, color: [f32; 4], axis_color: [f32; 4], camera: &Camera, vp: (u32, u32)) {
    list.line(joint.a, joint.b, width, color);
    list.cross(joint.a, JOINT_CROSS_PX / camera.pixels_per_unit(vp.0, vp.1), width, color);
    if let Some(axis) = joint.axis {
        let end = |s: f32| [joint.a[0] + axis[0] * s, joint.a[1] + axis[1] * s];
        list.line(end(-JOINT_AXIS_HALF), end(JOINT_AXIS_HALF), width, axis_color);
    }
}

/// Fill color of the anchor handles of the selected joint.
pub const HANDLE_COLOR: [f32; 4] = [1.0, 0.9, 0.3, 1.0];
/// Ring color of the anchor handles.
pub const HANDLE_RING: [f32; 4] = [0.1, 0.1, 0.12, 1.0];
/// Radius of an anchor handle, in pixels. The same radius is the grab distance.
const HANDLE_PX: f32 = 7.0;

/// Which anchors of a joint a handle drag moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorGrab {
    /// The anchor on the first body.
    A,
    /// The anchor on the second body.
    B,
    /// Both anchors, because they lie on the same spot (a pin's joint point).
    Both,
}

/// What a press on an anchor handle grabbed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnchorHit {
    /// The joint's entity.
    pub joint: Entity,
    pub grab: AnchorGrab,
    /// World position of the handle that was hit.
    pub center: [f32; 2],
    /// The joint is as long as its anchors are apart, so the drag keeps its length fitting.
    pub fits: bool,
}

/// How far the length of a joint may be from the distance of its anchors to still fit it.
pub(crate) const LENGTH_FITS: f32 = 0.01;

/// The anchor handle of the selected joint under a world point, if any. Only the selected joint
/// has handles. When both anchors are under the point and lie on the same spot, the hit moves
/// both. Otherwise the nearest anchor wins, the first one on a tie.
pub fn pick_anchor(joints: &[JointView], selected: Option<Entity>, world: [f32; 2], camera: &Camera, vp: (u32, u32)) -> Option<AnchorHit> {
    let joint = joints.iter().find(|j| Some(j.entity) == selected)?;
    let reach = HANDLE_PX / camera.pixels_per_unit(vp.0, vp.1);
    let dist = |p: [f32; 2], q: [f32; 2]| ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt();
    let (da, db) = (dist(joint.a, world), dist(joint.b, world));
    let (grab, center) = match (da <= reach, db <= reach) {
        (false, false) => return None,
        (true, true) if dist(joint.a, joint.b) <= reach * 0.25 => (AnchorGrab::Both, joint.a),
        (true, false) => (AnchorGrab::A, joint.a),
        (false, true) => (AnchorGrab::B, joint.b),
        (true, true) if da <= db => (AnchorGrab::A, joint.a),
        (true, true) => (AnchorGrab::B, joint.b),
    };
    let fits = grab != AnchorGrab::Both && joint.length.is_some_and(|length| (length - dist(joint.a, joint.b)).abs() <= LENGTH_FITS);
    Some(AnchorHit { joint: joint.entity, grab, center, fits })
}

/// The body-local anchors a drag to `world` gives: `(anchor_a, anchor_b)`, each only for the
/// anchors the grab moves. A local anchor is the world point taken back through the body's pose,
/// so it is measured from the body position, before the body angle.
pub fn dragged_anchors(joint: &JointView, grab: AnchorGrab, world: [f32; 2]) -> (Option<[f32; 2]>, Option<[f32; 2]>) {
    let a = matches!(grab, AnchorGrab::A | AnchorGrab::Both).then(|| joint.pose_a.to_local(world));
    let b = matches!(grab, AnchorGrab::B | AnchorGrab::Both).then(|| joint.pose_b.to_local(world));
    (a, b)
}

/// Adds the two anchor handles of the selected joint: a disc with a ring on the first anchor and
/// a square on the second. Drawn on top of the joint markers.
pub fn add_anchor_handles(list: &mut RenderList, joints: &[JointView], selected: Option<Entity>, camera: &Camera, vp: (u32, u32)) {
    let Some(joint) = joints.iter().find(|j| Some(j.entity) == selected) else { return };
    let r = HANDLE_PX / camera.pixels_per_unit(vp.0, vp.1);
    list.circle(joint.a, r, HANDLE_COLOR);
    list.circle_outline(joint.a, r, 20, 1.5, HANDLE_RING);
    let q = r * 0.85;
    list.quad(joint.b, [q, q], 0.0, HANDLE_COLOR);
    let corners = [[-q, -q], [q, -q], [q, q], [-q, q]].map(|c| [joint.b[0] + c[0], joint.b[1] + c[1]]);
    list.polyline(&corners, true, 1.5, HANDLE_RING);
}

/// Which entities a proposal touches, by GUID: `(changed, added, removed)`.
pub fn preview_marks(summary: &Summary) -> (Vec<Guid>, Vec<Guid>, Vec<Guid>) {
    let mut changed: Vec<Guid> = summary.fields_changed.iter().filter_map(|f| f.entity.clone()).collect();
    changed.extend(summary.entities_renamed.iter().map(|r| r.guid.clone()));
    changed.extend(summary.components_added.iter().map(|(g, _)| g.clone()));
    changed.extend(summary.components_removed.iter().map(|(g, _)| g.clone()));
    changed.sort();
    changed.dedup();
    let added = summary.entities_added.iter().map(|e| e.guid.clone()).collect();
    let removed = summary.entities_removed.iter().map(|e| e.guid.clone()).collect();
    (changed, added, removed)
}

/// A frame with the GUID map of its entities, to look bodies up by GUID.
pub struct Scene<'a> {
    /// The bodies of the frame.
    pub bodies: &'a [Drawable],
    /// The joints of the frame.
    pub joints: &'a [JointView],
    /// Its entities (handle, GUID).
    pub rows: &'a [EntityRow],
}

impl<'a> Scene<'a> {
    fn body_of(&self, guid: &Guid) -> Option<&'a Drawable> {
        let row = self.rows.iter().find(|r| r.guid.as_ref() == Some(guid))?;
        self.bodies.iter().find(|b| b.entity == row.entity)
    }

    /// The frame entity of a GUID.
    pub fn entity_of(&self, guid: &Guid) -> Option<Entity> {
        self.rows.iter().find(|r| r.guid.as_ref() == Some(guid)).map(|r| r.entity)
    }
}

/// Builds the render list of a proposal preview: `preview` is the staged
/// frame (drawn like any frame), `base` the document's own. Changed entities
/// get a cyan outline, added ones a green one; a changed entity that moved
/// leaves a ghost at its old place, and removed ones are drawn as ghosts
/// from `base`. Joints are marked the same way with their lines, and one that lost
/// a body is a ghost too. `selected` is the entity (of `preview`) to highlight.
pub fn build_preview_list(preview: &Scene<'_>, base: &Scene<'_>, summary: &Summary, selected: Option<Entity>, camera: &Camera, vp: (u32, u32)) -> RenderList {
    let mut list = build_list(preview.bodies, selected, camera, vp);
    let (changed, added, removed) = preview_marks(summary);
    let mark = |list: &mut RenderList, guid: &Guid, color: [f32; 4]| {
        if let Some(b) = preview.body_of(guid) {
            shape_outline(list, b.pos, b.angle, &b.outline, 3.0, color);
        }
    };
    for g in &changed {
        mark(&mut list, g, PREVIEW_CHANGED);
        if let (Some(new), Some(old)) = (preview.body_of(g), base.body_of(g)) {
            if new.pos != old.pos {
                shape_outline(&mut list, old.pos, old.angle, &old.outline, 2.0, PREVIEW_GHOST);
                list.line(old.pos, new.pos, 1.5, PREVIEW_GHOST);
            }
        }
    }
    for g in &added {
        mark(&mut list, g, PREVIEW_ADDED);
    }
    for g in &removed {
        if let Some(b) = base.body_of(g) {
            shape_outline(&mut list, b.pos, b.angle, &b.outline, 2.0, PREVIEW_GHOST);
            list.cross(b.pos, 6.0 / camera.pixels_per_unit(vp.0, vp.1), 2.0, PREVIEW_GHOST);
        }
    }
    add_preview_joints(&mut list, preview, base, [&changed, &added, &removed], selected, camera, vp);
    list
}

/// The joint part of [`build_preview_list`].
fn add_preview_joints(list: &mut RenderList, preview: &Scene<'_>, base: &Scene<'_>, marks: [&[Guid]; 3], selected: Option<Entity>, camera: &Camera, vp: (u32, u32)) {
    let place = |joint: &JointView| (joint.entity, (joint.a, joint.b, joint.axis));
    for mark in joint_marks((preview.joints, preview.rows), (base.joints, base.rows), marks, selected, place) {
        joint_marker(list, mark.joint, mark.width, mark.color, mark.axis_color, camera, vp);
    }
}

/// How a proposal preview draws one joint, in 2D and in 3D.
pub(crate) struct JointMark<'a, J> {
    pub(crate) joint: &'a J,
    pub(crate) width: f32,
    pub(crate) color: [f32; 4],
    pub(crate) axis_color: [f32; 4],
}

/// The joints a proposal preview draws, in drawing order: the ghosts of `base` first, so that the
/// staged joints are on top of them. A scene is its joints and its rows; `marks` are the changed,
/// added and removed entities, and `place` gives the entity of a joint and where it is drawn.
/// A joint that only follows a moved body has no mark.
pub(crate) fn joint_marks<'a, J, P: PartialEq>(
    preview: (&'a [J], &[EntityRow]),
    base: (&'a [J], &[EntityRow]),
    marks: [&[Guid]; 3],
    selected: Option<Entity>,
    place: impl Fn(&J) -> (Entity, P),
) -> Vec<JointMark<'a, J>> {
    if preview.0.is_empty() && base.0.is_empty() {
        return Vec::new();
    }
    let [changed, added, removed] = marks;
    let guids: BTreeMap<Entity, &Guid> = preview.1.iter().filter_map(|r| Some((r.entity, r.guid.as_ref()?))).collect();
    let entities: BTreeMap<&Guid, Entity> = guids.iter().map(|(entity, guid)| (*guid, *entity)).collect();
    let staged: BTreeMap<Entity, P> = preview.0.iter().map(&place).collect();
    let base_guids: BTreeMap<Entity, &Guid> = base.1.iter().filter_map(|r| Some((r.entity, r.guid.as_ref()?))).collect();
    let mut out = Vec::new();
    for joint in base.0 {
        let (entity, old) = place(joint);
        let Some(guid) = base_guids.get(&entity) else { continue };
        let ghost = match entities.get(guid) {
            Some(entity) => match staged.get(entity) {
                Some(new) => changed.contains(guid) && *new != old,
                // The entity is still there, but it is no joint of two bodies any more.
                None => true,
            },
            None => removed.contains(guid),
        };
        if ghost {
            out.push(JointMark { joint, width: 2.0, color: PREVIEW_GHOST, axis_color: PREVIEW_GHOST });
        }
    }
    for joint in preview.0 {
        let entity = place(joint).0;
        let guid = guids.get(&entity);
        let marked = |marks: &[Guid]| guid.is_some_and(|guid| marks.contains(guid));
        let (width, color) = if marked(added) {
            (3.0, PREVIEW_ADDED)
        } else if marked(changed) {
            (3.0, PREVIEW_CHANGED)
        } else if selected == Some(entity) {
            // Not only wide: a changed joint is wide too, and its color is close to that of any joint.
            (JOINT_WIDTH_SELECTED, HIGHLIGHT)
        } else {
            (JOINT_WIDTH, JOINT_COLOR)
        };
        out.push(JointMark { joint, width, color, axis_color: JOINT_AXIS_COLOR });
    }
    out
}

/// Draws the pulses of entities an agent just edited: an outline and a ring that
/// grows and fades. `fade` is 1 at the start of a pulse and 0 at its end. Entities
/// that are not drawn (no body and collider, or gone) are skipped.
pub fn add_pulses(list: &mut RenderList, bodies: &[Drawable], pulses: &[(Entity, f32)]) {
    for (entity, fade) in pulses {
        let Some(b) = bodies.iter().find(|b| b.entity == *entity) else { continue };
        let color = [PULSE[0], PULSE[1], PULSE[2], fade.clamp(0.0, 1.0)];
        shape_outline(list, b.pos, b.angle, &b.outline, 2.0 + 3.0 * fade, color);
        let ring = b.outline.extent() + 0.25 + (1.0 - fade) * 1.5;
        list.circle_outline(b.pos, ring, 40, 2.0, color);
    }
}

/// The body under a world point: the last one drawn (on top) that contains it.
pub fn pick(bodies: &[Drawable], world: [f32; 2]) -> Option<Entity> {
    bodies.iter().rev().find(|b| b.hit(world)).map(|b| b.entity)
}

/// World position of a frame entity's body.
pub fn body_pos(bodies: &[Drawable], entity: Entity) -> Option<[f32; 2]> {
    bodies.iter().find(|b| b.entity == entity).map(|b| b.pos)
}

// ---- GPU ----

/// The offscreen target and renderer of the viewport, with no UI attached
/// (tests use it directly).
pub struct ViewportGpu {
    target: OffscreenTarget<Wgpu>,
    renderer: Renderer<Wgpu>,
}

impl ViewportGpu {
    /// A target of `size` pixels on `rhi`.
    pub fn new(rhi: &Wgpu, size: (u32, u32)) -> Self {
        let target = OffscreenTarget::new(rhi, size.0, size.1, TARGET_FORMAT);
        let renderer = Renderer::new(rhi.clone(), target.format());
        Self { target, renderer }
    }

    /// The target.
    pub fn target(&self) -> &OffscreenTarget<Wgpu> {
        &self.target
    }

    /// Resizes the target if `size` differs, then draws.
    pub fn render(&mut self, size: (u32, u32), list: &RenderList, camera: &Camera) {
        self.target.resize(size.0, size.1);
        self.target.render(&mut self.renderer, list, camera);
    }

    /// Render optional background sprites into the same offscreen target before
    /// the existing shape list. Actor sprites remain in the editor's existing
    /// egui paint path; the caller admits their shared budget and assets first.
    /// The compositor must use this viewport's device and target format.
    #[cfg(feature = "sprites")]
    pub fn render_composed(
        &mut self,
        size: (u32, u32),
        list: &RenderList,
        camera: &Camera,
        compositor: &mut orr_sample::project_compositor::ProjectCompositor<Wgpu>,
        background: &[orr_sample::project_compositor::SpriteDraw],
    ) -> Result<(), String> {
        if background.is_empty() {
            self.render(size, list, camera);
            return Ok(());
        }
        self.target.resize(size.0, size.1);
        self.target.render_into(|_, view, size| {
            compositor.draw_with_background(view, size, list, background, &[], camera)
        })
    }

    /// Waits for the GPU and reads the pixels back (RGBA8, sRGB encoded, top row first).
    pub fn read_rgba8(&self) -> Vec<u8> {
        self.target.read_rgba8()
    }

    /// Adapter name, for the status bar.
    pub fn adapter_name(&self) -> String {
        self.renderer.rhi().adapter_name()
    }
}

/// [`ViewportGpu`] on eframe's device, shown in egui as a native texture.
pub struct GpuViewport {
    gpu: ViewportGpu,
    state: egui_wgpu::RenderState,
    id: egui::TextureId,
    generation: u64,
}

impl GpuViewport {
    /// Wraps eframe's device and queue (`orr_rhi::Wgpu::from_parts`) and
    /// registers the offscreen texture with egui.
    pub fn new(state: &egui_wgpu::RenderState, size: (u32, u32)) -> Self {
        let rhi = Wgpu::from_parts(state.instance.clone(), state.adapter.clone(), state.device.clone(), state.queue.clone());
        let gpu = ViewportGpu::new(&rhi, size);
        let id = state.renderer.write().register_native_texture(&state.device, gpu.target().sample_view(), egui_wgpu::wgpu::FilterMode::Linear);
        let generation = gpu.target().generation();
        Self { gpu, state: state.clone(), id, generation }
    }

    /// Draws `list` at `size` pixels and returns the texture to show.
    pub fn render(&mut self, size: (u32, u32), list: &RenderList, camera: &Camera) -> egui::TextureId {
        self.gpu.render(size, list, camera);
        let generation = self.gpu.target().generation();
        if generation != self.generation {
            self.generation = generation;
            self.state.renderer.write().update_egui_texture_from_wgpu_texture(
                &self.state.device,
                self.gpu.target().sample_view(),
                egui_wgpu::wgpu::FilterMode::Linear,
                self.id,
            );
        }
        self.id
    }

    /// Optional composed background, with one final sample-view refresh rather
    /// than one copy per sprite pass. GPU and egui atlas textures are separate
    /// backend resources, even when they share admitted AssetKey/source bytes.
    #[cfg(feature = "sprites")]
    pub fn render_composed(
        &mut self,
        size: (u32, u32),
        list: &RenderList,
        camera: &Camera,
        compositor: &mut orr_sample::project_compositor::ProjectCompositor<Wgpu>,
        background: &[orr_sample::project_compositor::SpriteDraw],
    ) -> Result<egui::TextureId, String> {
        if background.is_empty() {
            return Ok(self.render(size, list, camera));
        }
        self.gpu.render_composed(size, list, camera, compositor, background)?;
        let generation = self.gpu.target().generation();
        if generation != self.generation {
            self.generation = generation;
            self.state.renderer.write().update_egui_texture_from_wgpu_texture(
                &self.state.device,
                self.gpu.target().sample_view(),
                egui_wgpu::wgpu::FilterMode::Linear,
                self.id,
            );
        }
        Ok(self.id)
    }

    /// The inner offscreen target (for readback in tests).
    pub fn gpu(&self) -> &ViewportGpu {
        &self.gpu
    }
}

impl Drop for GpuViewport {
    fn drop(&mut self) {
        self.state.renderer.write().free_texture(&self.id);
    }
}
