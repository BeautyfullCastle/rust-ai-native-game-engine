//! Move, rotate and scale handles of the 3D viewport: the handle geometry on screen, hit testing
//! and the drag maths. Screen values are egui points.

mod pose;

use egui::{Pos2, Rect, Vec2};
use orr_render::{math3, Camera3D, Projection};
pub use pose::{Delta, Orientation, Pose, Size};

/// On-screen length of an axis handle, in points.
pub const LENGTH: f32 = 80.0;
/// How far from a line the pointer still hits it, in points.
const REACH: f32 = 7.0;
const BOX_HALF: f32 = 6.0;
const RING_STEPS: usize = 64;
/// An axis this close to the view direction cannot be dragged and is hidden.
const AXIS_FACING: f32 = 0.97;
/// A plane or ring whose normal is this close to the screen plane is seen edge-on.
const EDGE_ON: f32 = 0.2;

pub const MOVE_SNAP: f64 = 0.5;
pub const ROTATE_SNAP_DEGREES: f64 = 15.0;
pub const SCALE_SNAP: f64 = 0.1;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tool {
    None,
    #[default]
    Move,
    Rotate,
    Scale,
}

/// One handle. The index is the axis (0 = X); a plane is named by its normal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Axis(usize),
    Plane(usize),
    Ring(usize),
    ScaleAxis(usize),
    ScaleAll,
}

/// The camera and the rectangle the picture is drawn in.
pub struct View<'a> {
    pub camera: &'a Camera3D,
    pub rect: Rect,
    /// Pixels per point.
    pub ppp: f32,
}

impl View<'_> {
    fn size(&self) -> (u32, u32) {
        (((self.rect.width() * self.ppp).round() as u32).max(1), ((self.rect.height() * self.ppp).round() as u32).max(1))
    }
    pub fn project(&self, world: [f32; 3]) -> Option<Pos2> {
        let p = self.camera.world_to_screen(world, self.size())?;
        Some(self.rect.min + egui::vec2(p[0], p[1]) / self.ppp)
    }
    pub fn ray(&self, at: Pos2) -> ([f32; 3], [f32; 3]) {
        let p = (at - self.rect.min) * self.ppp;
        self.camera.screen_ray([p.x, p.y], self.size())
    }
    /// Unit vector from the eye through `origin`.
    fn view_direction(&self, origin: [f32; 3]) -> [f32; 3] {
        match self.camera.projection {
            Projection::Perspective { .. } => math3::normalize(math3::sub(origin, self.camera.eye)),
            Projection::Orthographic { .. } => self.camera.forward(),
        }
    }
    /// The world length that shows as `points` at `origin`; `None` when `origin` is behind the camera.
    pub fn world_length(&self, origin: [f32; 3], points: f32) -> Option<f32> {
        let per_height = match self.camera.projection {
            Projection::Perspective { fov_y, near, .. } => {
                let depth = math3::dot(math3::sub(origin, self.camera.eye), self.camera.forward());
                (depth > near).then(|| 2.0 * depth * (fov_y * 0.5).tan())?
            }
            Projection::Orthographic { half_height, .. } => 2.0 * half_height,
        };
        Some(points * per_height / self.rect.height().max(1.0))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Arrow(Pos2, Pos2),
    /// A line with a box at its end.
    Stick(Pos2, Pos2),
    Quad([Pos2; 4]),
    Ring(Vec<Pos2>),
    Box(Pos2),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Handle {
    pub part: Part,
    pub shape: Shape,
}

fn offset(origin: [f32; 3], a: [f32; 3], s: f32, b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| origin[i] + a[i] * s + b[i] * t)
}

/// The handles of `tool` at `origin`, in draw order. `per_axis` is [`Pose::scales_per_axis`].
pub fn handles(view: &View<'_>, tool: Tool, origin: [f32; 3], axes: [[f32; 3]; 3], per_axis: bool) -> Vec<Handle> {
    let mut out = Vec::new();
    let (Some(length), Some(center)) = (view.world_length(origin, LENGTH), view.project(origin)) else { return out };
    let toward = view.view_direction(origin);
    let facing = |axis: [f32; 3]| math3::dot(axis, toward).abs();
    let tip = |axis: [f32; 3], at: f32| view.project(offset(origin, axis, at, axis, 0.0));
    match tool {
        Tool::None => {}
        Tool::Move => {
            for (n, &normal) in axes.iter().enumerate() {
                if facing(normal) < EDGE_ON {
                    continue;
                }
                let (a, b) = (axes[(n + 1) % 3], axes[(n + 2) % 3]);
                let corners = [(0.28, 0.28), (0.52, 0.28), (0.52, 0.52), (0.28, 0.52)].map(|(s, t)| view.project(offset(origin, a, s * length, b, t * length)));
                if let [Some(p), Some(q), Some(r), Some(s)] = corners {
                    out.push(Handle { part: Part::Plane(n), shape: Shape::Quad([p, q, r, s]) });
                }
            }
            for (n, &axis) in axes.iter().enumerate() {
                if facing(axis) > AXIS_FACING {
                    continue;
                }
                if let (Some(a), Some(b)) = (tip(axis, length * 0.18), tip(axis, length)) {
                    out.push(Handle { part: Part::Axis(n), shape: Shape::Arrow(a, b) });
                }
            }
        }
        Tool::Rotate => {
            for n in 0..3 {
                let (u, v) = (axes[(n + 1) % 3], math3::cross(axes[n], axes[(n + 1) % 3]));
                let points: Option<Vec<Pos2>> = (0..=RING_STEPS)
                    .map(|i| {
                        let angle = std::f32::consts::TAU * i as f32 / RING_STEPS as f32;
                        view.project(offset(origin, u, angle.cos() * length, v, angle.sin() * length))
                    })
                    .collect();
                if let Some(points) = points {
                    out.push(Handle { part: Part::Ring(n), shape: Shape::Ring(points) });
                }
            }
        }
        Tool::Scale => {
            if per_axis {
                for (n, &axis) in axes.iter().enumerate() {
                    if facing(axis) > AXIS_FACING {
                        continue;
                    }
                    if let Some(end) = tip(axis, length) {
                        out.push(Handle { part: Part::ScaleAxis(n), shape: Shape::Stick(center, end) });
                    }
                }
            }
            out.push(Handle { part: Part::ScaleAll, shape: Shape::Box(center) });
        }
    }
    out
}

fn segment_distance(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab: Vec2 = b - a;
    let t = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

fn inside_quad(p: Pos2, quad: &[Pos2; 4]) -> bool {
    let side = |i: usize| {
        let (a, b) = (quad[i], quad[(i + 1) % 4]);
        (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
    };
    (0..4).all(|i| side(i) >= 0.0) || (0..4).all(|i| side(i) <= 0.0)
}

/// The handle under `at`: the nearest one, later handles winning a tie.
pub fn hit(handles: &[Handle], at: Pos2) -> Option<Part> {
    let distance = |shape: &Shape| match shape {
        Shape::Box(c) => (Rect::from_center_size(*c, Vec2::splat(2.0 * BOX_HALF + 4.0)).contains(at)).then_some(0.0),
        Shape::Quad(quad) => inside_quad(at, quad).then_some(1.0),
        Shape::Arrow(a, b) | Shape::Stick(a, b) => Some(segment_distance(at, *a, *b)).filter(|d| *d <= REACH),
        Shape::Ring(points) => points.windows(2).map(|s| segment_distance(at, s[0], s[1])).min_by(f32::total_cmp).filter(|d| *d <= REACH),
    };
    handles.iter().rev().filter_map(|h| Some((distance(&h.shape)?, h.part))).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, part)| part)
}

/// Paints the handles. `color` picks the color of each part.
pub fn paint(painter: &egui::Painter, handles: &[Handle], color: impl Fn(Part) -> egui::Color32) {
    for handle in handles {
        let color = color(handle.part);
        let stroke = egui::Stroke::new(3.0, color);
        match &handle.shape {
            Shape::Arrow(a, b) => {
                let along = (*b - *a).normalized();
                let side = along.rot90() * 5.0;
                let base = *b - along * 12.0;
                painter.line_segment([*a, base], stroke);
                painter.add(egui::Shape::convex_polygon(vec![*b, base + side, base - side], color, egui::Stroke::NONE));
            }
            Shape::Stick(a, b) => {
                painter.line_segment([*a, *b], stroke);
                painter.rect_filled(Rect::from_center_size(*b, Vec2::splat(2.0 * BOX_HALF)), 1.0, color);
            }
            Shape::Quad(quad) => {
                painter.add(egui::Shape::convex_polygon(quad.to_vec(), color.gamma_multiply(0.35), egui::Stroke::new(1.5, color)));
            }
            Shape::Ring(points) => {
                painter.add(egui::Shape::line(points.clone(), egui::Stroke::new(2.5, color)));
            }
            Shape::Box(c) => {
                painter.rect_filled(Rect::from_center_size(*c, Vec2::splat(2.0 * BOX_HALF)), 1.0, color);
            }
        }
    }
}

/// The parameter along the line `origin + axis * t` that is closest to the ray.
pub fn ray_axis(origin: [f32; 3], axis: [f32; 3], ray: ([f32; 3], [f32; 3])) -> Option<f32> {
    let (ro, rd) = ray;
    let w = math3::sub(origin, ro);
    let (b, d, e) = (math3::dot(axis, rd), math3::dot(axis, w), math3::dot(rd, w));
    let denominator = 1.0 - b * b;
    (denominator > 1e-4).then(|| (b * e - d) / denominator).filter(|t| t.is_finite())
}

/// Where the ray meets the plane through `origin` with this normal.
pub fn ray_plane(origin: [f32; 3], normal: [f32; 3], ray: ([f32; 3], [f32; 3])) -> Option<[f32; 3]> {
    let (ro, rd) = ray;
    let facing = math3::dot(rd, normal);
    if facing.abs() < 1e-4 {
        return None;
    }
    let t = math3::dot(math3::sub(origin, ro), normal) / facing;
    (t > 0.0 && t.is_finite()).then(|| offset(ro, rd, t, rd, 0.0))
}

/// The angle of `point` around `axis` through `origin`, counterclockwise seen from the axis tip.
pub fn ring_angle(origin: [f32; 3], axis: [f32; 3], point: [f32; 3]) -> Option<f32> {
    let reference = if axis[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let u = math3::normalize(math3::cross(axis, reference));
    let v = math3::cross(axis, u);
    let p = math3::sub(point, origin);
    let (x, y) = (math3::dot(p, u), math3::dot(p, v));
    (x.hypot(y) > 1e-5).then(|| y.atan2(x))
}

pub fn snapped(value: f64, step: Option<f64>) -> f64 {
    step.map_or(value, |step| (value / step).round() * step)
}

/// A drag of one handle. Values are relative to where the pointer went down.
pub struct Drag {
    pub part: Part,
    origin: [f32; 3],
    axes: [[f32; 3]; 3],
    press: Pos2,
    length: f32,
    /// Axis parameter, plane point or ring angle under the press.
    grab: [f32; 3],
    /// Set for a ring seen edge-on: the screen direction of a positive turn.
    tangent: Option<Vec2>,
    last_angle: f32,
    turned: f64,
    last: Delta,
}

impl Drag {
    pub fn start(view: &View<'_>, part: Part, origin: [f32; 3], axes: [[f32; 3]; 3], press: Pos2) -> Option<Self> {
        let length = view.world_length(origin, LENGTH)?;
        let ray = view.ray(press);
        let mut drag = Self { part, origin, axes, press, length, grab: [0.0; 3], tangent: None, last_angle: 0.0, turned: 0.0, last: Delta::Move([0.0; 3]) };
        match part {
            Part::Axis(n) | Part::ScaleAxis(n) => drag.grab[0] = ray_axis(origin, axes[n], ray)?,
            Part::Plane(n) => drag.grab = ray_plane(origin, axes[n], ray)?,
            Part::Ring(n) => {
                let toward = view.view_direction(origin);
                let angle = ray_plane(origin, axes[n], ray).and_then(|p| ring_angle(origin, axes[n], p));
                match angle {
                    Some(angle) if math3::dot(axes[n], toward).abs() >= EDGE_ON => drag.last_angle = angle,
                    _ => {
                        let near = math3::cross(axes[n], toward.map(|v| -v));
                        let end = view.project(offset(origin, near, length, near, 0.0))?;
                        drag.tangent = Some((end - view.project(origin)?).normalized());
                    }
                }
            }
            Part::ScaleAll => {}
        }
        Some(drag)
    }

    /// The change for the pointer at `at`. Keeps the last one where the pointer gives no value.
    pub fn delta(&mut self, view: &View<'_>, at: Pos2, snap: bool) -> Delta {
        let ray = view.ray(at);
        let step = |step: f64| snap.then_some(step);
        let next = match self.part {
            Part::Axis(n) => ray_axis(self.origin, self.axes[n], ray).map(|t| {
                let mut by = [0.0; 3];
                by[n] = snapped(f64::from(t - self.grab[0]), step(MOVE_SNAP));
                Delta::Move(by)
            }),
            Part::Plane(n) => ray_plane(self.origin, self.axes[n], ray).map(|p| {
                let mut by = [0.0; 3];
                for i in [(n + 1) % 3, (n + 2) % 3] {
                    by[i] = snapped(f64::from(p[i] - self.grab[i]), step(MOVE_SNAP));
                }
                Delta::Move(by)
            }),
            Part::Ring(n) => {
                if let Some(tangent) = self.tangent {
                    self.turned = f64::from((at - self.press).dot(tangent) / LENGTH);
                } else if let Some(angle) = ray_plane(self.origin, self.axes[n], ray).and_then(|p| ring_angle(self.origin, self.axes[n], p)) {
                    // Summed frame by frame, so a drag can pass half a turn.
                    let step = f64::from(angle - self.last_angle);
                    self.turned += (step + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
                    self.last_angle = angle;
                }
                Some(Delta::Turn { axis: n, radians: snapped(self.turned, step(ROTATE_SNAP_DEGREES.to_radians())) })
            }
            Part::ScaleAxis(n) => ray_axis(self.origin, self.axes[n], ray).map(|t| {
                let mut by = [1.0; 3];
                by[n] = factor(1.0 + f64::from((t - self.grab[0]) / self.length), snap);
                Delta::Scale(by)
            }),
            Part::ScaleAll => {
                let moved = at - self.press;
                Some(Delta::Scale([factor(1.0 + f64::from((moved.x - moved.y) / LENGTH), snap); 3]))
            }
        };
        if let Some(next) = next {
            self.last = next;
        }
        self.last
    }
}

fn factor(raw: f64, snap: bool) -> f64 {
    let least = if snap { SCALE_SNAP } else { 0.01 };
    snapped(raw, snap.then_some(SCALE_SNAP)).max(least)
}

#[cfg(test)]
mod tests;
