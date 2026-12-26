//! A quaternion field shown as Euler angles in degrees.
//!
//! The order is Z, then X, then Y (`q = qy * qx * qz`), like Unity and `orr_gfx::Transform3`.
//! Only the view converts: what is written is a normalized fixed-point quaternion.

use egui::{Id, Ui};
use orr_fp::{FPQuat, FP};
use orr_reflect::{Kind, Range, TaggedDesc, Value};

use super::{axis_fields, override_mark, InspEvent};
use crate::editor::{fp_of_f64, fp_to_f64};

/// Hover text of the angle row.
const ORDER: &str = "Degrees, applied Z (roll), then X (pitch), then Y (yaw), like Unity and Transform3.";
const AXES: [&str; 3] = ["x", "y", "z"];
/// Typed or dragged angles beyond this are refused.
const LIMIT: i64 = 360_000 << 16;
/// Typed descriptions remembered per field, so that undo and redo bring the typed numbers back.
const KEPT: usize = 32;

/// The stored quaternion, when this tagged value is one.
pub(super) fn quaternion(tagged: &TaggedDesc, kind: &str, values: &[(String, Value)]) -> Option<FPQuat> {
    let variant = tagged.variants.iter().find(|v| v.name == kind)?;
    let names = ["x", "y", "z", "w"];
    if kind != "unit" || variant.fields.len() != 4 || !variant.fields.iter().zip(names).all(|(f, n)| f.name == n && matches!(f.ty.kind, Kind::Fixed { .. })) {
        return None;
    }
    let part = |name: &str| match values.iter().find(|(n, _)| n == name)? {
        (_, Value::Fixed(v)) => Some(*v),
        _ => None,
    };
    Some(FPQuat::new(part("x")?, part("y")?, part("z")?, part("w")?))
}

/// Sine and cosine of half an angle given in degrees (raw `FP`).
fn half_angle(degrees: i64) -> (FP, FP) {
    const TURN: i64 = 360 << 16;
    const PI_Q32: i128 = 13_493_037_705;
    // Within half a turn, so that whole turns give the same sign of quaternion.
    let mut d = degrees.rem_euclid(TURN);
    if d > TURN / 2 {
        d -= TURN;
    }
    let radians = (i128::from(d) * PI_Q32 + (180 << 32)) / (360 << 32);
    FP::from_raw(radians as i64).sin_cos()
}

/// Fixed-point only, so the same numbers give the same bits on every machine.
fn from_degrees([x, y, z]: [i64; 3]) -> FPQuat {
    let ((sx, cx), (sy, cy), (sz, cz)) = (half_angle(x), half_angle(y), half_angle(z));
    let o = FP::ZERO;
    FPQuat::new(o, sy, o, cy).hamilton_mul(FPQuat::new(sx, o, o, cx)).hamilton_mul(FPQuat::new(o, o, sz, cz)).normalize_or_identity()
}

/// Degrees of a stored quaternion, x in -90..=90. Display only.
fn to_degrees(q: FPQuat) -> [f64; 3] {
    let [x, y, z, w] = [q.x, q.y, q.z, q.w].map(fp_to_f64);
    let n = x * x + y * y + z * z + w * w;
    if n <= 0.0 {
        return [0.0; 3];
    }
    let s = 2.0 / n;
    let (r00, r01) = (1.0 - s * (y * y + z * z), s * (x * y - w * z));
    let (r02, r22) = (s * (x * z + w * y), 1.0 - s * (x * x + y * y));
    let (r10, r11) = (s * (x * y + w * z), 1.0 - s * (x * x + z * z));
    let (r20, r21) = (s * (x * z - w * y), s * (y * z + w * x));
    let sin_x = s * (w * x - y * z);
    let cos_x = r10.hypot(r11);
    let angles = if cos_x < 5e-4 {
        // Gimbal lock: only y and z together are defined, so z is shown as 0.
        [std::f64::consts::FRAC_PI_2.copysign(sin_x), (-r20).atan2(r00), 0.0]
    } else {
        let yaw = r02.atan2(r22);
        // Solved from the yaw found, so that noise in the yaw near the poles cancels out.
        let (sin_y, cos_y) = yaw.sin_cos();
        [sin_x.atan2(cos_x), yaw, (sin_y * r21 - cos_y * r01).atan2(cos_y * r00 - sin_y * r20)]
    };
    angles.map(f64::to_degrees)
}

/// Angles as written from (`exact`) and as shown.
#[derive(Clone, Copy, Default)]
struct Angles {
    exact: [i64; 3],
    shown: [i64; 3],
}

impl Angles {
    fn of(q: FPQuat) -> Self {
        let degrees = to_degrees(q);
        let raw = |v: f64| fp_of_f64(v).map_or(0, FP::raw);
        // Two decimals hide the quantization of the stored quaternion (about 0.002 degrees).
        Self { exact: degrees.map(raw), shown: degrees.map(|v| raw((v * 100.0).round() / 100.0)) }
    }
}

#[derive(Clone, Default)]
struct Typed(Vec<(FPQuat, Angles)>);

/// The angles of the running drag; the stored value may lag behind them.
#[derive(Clone, Copy, Default)]
struct Drag {
    angles: Angles,
    /// The drag has its own remembered entry, the newest one.
    remembered: bool,
}

/// What the row remembers between frames.
#[derive(Clone)]
struct Memory {
    typed: Typed,
    drag: Option<Drag>,
}

impl Memory {
    fn load(ui: &Ui, id: Id) -> Self {
        let released = !ui.input(|i| i.pointer.any_down());
        ui.data(|d| Self { typed: d.get_temp(id).unwrap_or_default(), drag: d.get_temp(id).filter(|_| !released) })
    }

    fn store(self, ui: &Ui, id: Id) {
        ui.data_mut(|d| {
            d.insert_temp(id, self.typed);
            match self.drag {
                Some(drag) => {
                    d.insert_temp(id, drag);
                }
                None => d.remove::<Drag>(id),
            }
        });
    }

    fn angles(&self, q: FPQuat) -> Angles {
        let typed = || self.typed.0.iter().rev().find(|(of, _)| *of == q).map(|(_, a)| *a);
        self.drag.map(|d| d.angles).or_else(typed).unwrap_or_else(|| Angles::of(q))
    }

    /// Replaces one angle and returns the quaternion to store.
    fn set(&mut self, angles: &mut Angles, axis: usize, raw: i64) -> FPQuat {
        // A drag keeps one entry, so that it cannot push older ones out.
        if self.drag.is_some_and(|d| d.remembered) {
            self.typed.0.pop();
        }
        (angles.exact[axis], angles.shown[axis]) = (raw, raw);
        let next = from_degrees(angles.exact);
        self.typed.0.retain(|(of, _)| *of != next);
        self.typed.0.push((next, *angles));
        if self.typed.0.len() > KEPT {
            self.typed.0.remove(0);
        }
        self.drag = self.drag.map(|_| Drag { angles: *angles, remembered: true });
        next
    }
}

fn value_of(q: FPQuat) -> Value {
    let parts = [("x", q.x), ("y", q.y), ("z", q.z), ("w", q.w)];
    Value::Variant("unit".into(), parts.into_iter().map(|(n, v)| (n.into(), Value::Fixed(v))).collect())
}

/// Draws `label x y z`, then the override mark. Edits become one `Set` of the whole quaternion at `path`.
#[allow(clippy::too_many_arguments)]
pub(super) fn row(ui: &mut Ui, id: Id, label: &str, path: &str, q: FPQuat, doc: &str, out: &mut Vec<InspEvent>) {
    let mut memory = Memory::load(ui, id);
    let mut angles = memory.angles(q);
    let hover = if doc.is_empty() { ORDER.to_string() } else { format!("{doc}\n{ORDER}") };

    let mut events = Vec::new();
    ui.horizontal_wrapped(|ui| {
        ui.label(label).on_hover_text(&hover);
        let axes = [("x", angles.shown[0]), ("y", angles.shown[1]), ("z", angles.shown[2])];
        axis_fields(ui, id.with("euler"), path, label, &axes, &Range::default(), &hover, &mut events);
        override_mark(ui, path, out);
    });

    for event in events {
        match event {
            InspEvent::Set { path: leaf, value: Value::Fixed(v) } => {
                let Some(axis) = AXES.iter().position(|a| leaf.ends_with(a)) else { continue };
                if v.raw().unsigned_abs() > LIMIT as u64 {
                    out.push(InspEvent::Error(format!("{label}.{}: angles must be within -360000..=360000 degrees", AXES[axis])));
                    continue;
                }
                let value = value_of(memory.set(&mut angles, axis, v.raw()));
                out.push(InspEvent::Set { path: path.to_string(), value });
            }
            InspEvent::Begin(name) => {
                memory.drag = Some(Drag { angles, remembered: false });
                out.push(InspEvent::Begin(name));
            }
            InspEvent::End => {
                memory.drag = None;
                out.push(InspEvent::End);
            }
            other => out.push(other),
        }
    }
    memory.store(ui, id);
}

#[cfg(test)]
#[path = "rotation_tests.rs"]
mod tests;
