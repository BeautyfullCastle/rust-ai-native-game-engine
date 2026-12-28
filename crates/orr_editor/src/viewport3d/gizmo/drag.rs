use super::{offset, Delta, Part, View, EDGE_ON, LENGTH, MOVE_SNAP, ROTATE_SNAP_DEGREES, SCALE_SNAP};
use egui::{Pos2, Vec2};
use orr_render::math3;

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
            Part::Spot(_) => drag.grab = ray_plane(origin, view.camera.forward(), ray)?,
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
            // Across the picture: the distance from the camera stays.
            Part::Spot(_) => ray_plane(self.origin, view.camera.forward(), ray).map(|p| Delta::Move(std::array::from_fn(|i| snapped(f64::from(p[i] - self.grab[i]), step(MOVE_SNAP))))),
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
