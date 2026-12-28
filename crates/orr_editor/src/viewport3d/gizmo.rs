//! Move, rotate and scale handles of the 3D viewport: the handle geometry on screen, hit testing
//! and the drag maths. Screen values are egui points.

mod drag;
mod pose;
mod subject;

pub use drag::{ray_axis, ray_plane, ring_angle, snapped, Drag};
use egui::{Pos2, Rect, Vec2};
use orr_render::{math3, Camera3D, Projection};
pub use pose::{Delta, Orientation, Pose, Size};
pub(crate) use pose::{BODY, COLLIDER};
pub use subject::{Anchors, Subject};

/// On-screen length of an axis handle, in points.
pub const LENGTH: f32 = 80.0;
/// How far from a line the pointer still hits it, in points.
const REACH: f32 = 7.0;
const BOX_HALF: f32 = 6.0;
/// Radius of a spot, in points.
const SPOT: f32 = 7.0;
const RING_STEPS: usize = 64;
/// Where an arrow starts and a plane square lies, as fractions of the handle length.
const ARROW_START: f32 = 0.18;
const PLANE_NEAR: f32 = 0.28;
const PLANE_FAR: f32 = 0.52;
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
    /// An anchor of a joint: 0 on its first body, 1 on its second.
    Spot(usize),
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
    /// A point to grab, round or square.
    Spot { at: Pos2, square: bool },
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
    let (Some(length), Some(center)) = (view.world_length(origin, LENGTH), view.project(origin)) else { return Vec::new() };
    let layout = Layout { view, origin, axes, length };
    match tool {
        Tool::None => Vec::new(),
        Tool::Move => layout.planes().chain(layout.arrows()).collect(),
        Tool::Rotate => layout.rings().collect(),
        Tool::Scale => {
            let mut out: Vec<_> = if per_axis { layout.sticks(center).collect() } else { Vec::new() };
            out.push(Handle { part: Part::ScaleAll, shape: Shape::Box(center) });
            out
        }
    }
}

struct Layout<'a> {
    view: &'a View<'a>,
    origin: [f32; 3],
    axes: [[f32; 3]; 3],
    length: f32,
}

impl Layout<'_> {
    fn facing(&self, axis: usize) -> f32 {
        math3::dot(self.axes[axis], self.view.view_direction(self.origin)).abs()
    }

    /// The screen point at these fractions of the handle length along `a` and `b`.
    fn point(&self, a: [f32; 3], s: f32, b: [f32; 3], t: f32) -> Option<Pos2> {
        self.view.project(offset(self.origin, a, s * self.length, b, t * self.length))
    }

    fn planes(&self) -> impl Iterator<Item = Handle> + '_ {
        (0..3).filter(|&n| self.facing(n) >= EDGE_ON).filter_map(|n| {
            let (a, b) = (self.axes[(n + 1) % 3], self.axes[(n + 2) % 3]);
            let corner = |s, t| self.point(a, s, b, t);
            let quad = [corner(PLANE_NEAR, PLANE_NEAR)?, corner(PLANE_FAR, PLANE_NEAR)?, corner(PLANE_FAR, PLANE_FAR)?, corner(PLANE_NEAR, PLANE_FAR)?];
            Some(Handle { part: Part::Plane(n), shape: Shape::Quad(quad) })
        })
    }

    fn arrows(&self) -> impl Iterator<Item = Handle> + '_ {
        (0..3).filter(|&n| self.facing(n) <= AXIS_FACING).filter_map(|n| {
            let at = |s| self.point(self.axes[n], s, self.axes[n], 0.0);
            Some(Handle { part: Part::Axis(n), shape: Shape::Arrow(at(ARROW_START)?, at(1.0)?) })
        })
    }

    fn sticks(&self, center: Pos2) -> impl Iterator<Item = Handle> + '_ {
        (0..3).filter(|&n| self.facing(n) <= AXIS_FACING).filter_map(move |n| {
            let end = self.point(self.axes[n], 1.0, self.axes[n], 0.0)?;
            Some(Handle { part: Part::ScaleAxis(n), shape: Shape::Stick(center, end) })
        })
    }

    fn rings(&self) -> impl Iterator<Item = Handle> + '_ {
        (0..3).filter_map(|n| {
            let u = self.axes[(n + 1) % 3];
            let v = math3::cross(self.axes[n], u);
            let points: Option<Vec<Pos2>> = (0..=RING_STEPS)
                .map(|i| {
                    let angle = std::f32::consts::TAU * i as f32 / RING_STEPS as f32;
                    self.point(u, angle.cos(), v, angle.sin())
                })
                .collect();
            Some(Handle { part: Part::Ring(n), shape: Shape::Ring(points?) })
        })
    }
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
        // Always before the other handles, the nearest spot first.
        Shape::Spot { at: spot, .. } => Some(at.distance(*spot)).filter(|d| *d <= SPOT + 2.0).map(|d| d - 100.0),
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
            Shape::Spot { at, square } => {
                let ring = egui::Stroke::new(1.5, crate::theme::gizmo::SPOT_RING);
                if *square {
                    painter.rect(Rect::from_center_size(*at, Vec2::splat(1.7 * SPOT)), 1.0, color, ring, egui::StrokeKind::Middle);
                } else {
                    painter.circle(*at, SPOT, color, ring);
                }
            }
            Shape::Box(c) => {
                painter.rect_filled(Rect::from_center_size(*c, Vec2::splat(2.0 * BOX_HALF)), 1.0, color);
            }
        }
    }
}

#[cfg(test)]
mod tests;
