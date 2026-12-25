//! The fields of the selected entity that the handles edit, and how a drag changes them.

use super::Tool;
use crate::editor::fp_of_f64;
use orr_fp::{FPQuat, FPVec3, FP};
use orr_reflect::Value;
use orr_render::math3;

pub const BODY: &str = "orr_physics3d::Body";
pub const COLLIDER: &str = "orr_physics3d::Collider";

/// Float noise of a pointer that is back where it started: no change.
const NOTHING: f64 = 1e-5;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Orientation {
    /// `Body.rot`.
    Quat(FPQuat),
    /// `Transform3.rotation`: pitch, yaw, roll in degrees.
    Degrees(FPVec3),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Size {
    /// `Transform3.scale`.
    Factors(FPVec3),
    /// Box collider half extents.
    Box(FPVec3),
    Sphere { radius: FP },
    Capsule { half_length: FP, radius: FP },
}

/// The fields of the selected entity that the handles edit. A physics body places its entity, so
/// `Body` and its collider win over a `Transform3`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pose {
    pub body: bool,
    pub pos: FPVec3,
    pub rot: Orientation,
    pub size: Option<Size>,
}

/// What a drag asks for, relative to the pose at its start.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Delta {
    /// World units along the world axes.
    Move([f64; 3]),
    /// Radians. For a body around a world axis; for Euler angles the angle of that axis.
    Turn { axis: usize, radians: f64 },
    /// Factors along the local axes.
    Scale([f64; 3]),
}

fn member<'a>(fields: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    fields.iter().find(|(n, _)| n == name).map(|(_, v)| v)
}
fn vec3(value: Option<&Value>) -> Option<FPVec3> {
    match value? {
        Value::Vec3(v) => Some(*v),
        _ => None,
    }
}
fn fixed(value: Option<&Value>) -> Option<FP> {
    match value? {
        Value::Fixed(v) => Some(*v),
        _ => None,
    }
}
fn component<'a>(components: &'a [(String, Value)], name: &str) -> Option<&'a [(String, Value)]> {
    match member(components, name)? {
        Value::Struct(fields) => Some(fields),
        _ => None,
    }
}

impl Pose {
    /// The editable pose of an entity with these component values, `None` when nothing places it.
    pub fn read(components: &[(String, Value)]) -> Option<Self> {
        if let Some(body) = component(components, BODY) {
            let Value::Variant(_, q) = member(body, "rot")? else { return None };
            let q = |name| fixed(member(q, name));
            let size = component(components, COLLIDER).and_then(|collider| {
                let Value::Variant(kind, shape) = member(collider, "shape")? else { return None };
                match kind.as_str() {
                    "box" => Some(Size::Box(vec3(member(shape, "half_extents"))?)),
                    "sphere" => Some(Size::Sphere { radius: fixed(member(shape, "radius"))? }),
                    "capsule" => Some(Size::Capsule { half_length: fixed(member(shape, "half_length"))?, radius: fixed(member(shape, "radius"))? }),
                    _ => None,
                }
            });
            let rot = Orientation::Quat(FPQuat::new(q("x")?, q("y")?, q("z")?, q("w")?));
            return Some(Self { body: true, pos: vec3(member(body, "pos"))?, rot, size });
        }
        let placed = component(components, orr_gfx::names::TRANSFORM)?;
        Some(Self {
            body: false,
            pos: vec3(member(placed, "position"))?,
            rot: Orientation::Degrees(vec3(member(placed, "rotation"))?),
            size: vec3(member(placed, "scale")).map(Size::Factors),
        })
    }

    /// True when `tool` has a field to edit.
    pub fn supports(&self, tool: Tool) -> bool {
        tool != Tool::Scale || self.size.is_some()
    }

    /// True when the size has one value per axis; else only uniform scale exists.
    pub fn scales_per_axis(&self) -> bool {
        matches!(self.size, Some(Size::Factors(_) | Size::Box(_)))
    }

    /// This pose with `delta` applied. A value that the delta does not touch keeps its exact bits.
    pub fn apply(&self, delta: Delta) -> Self {
        let mut next = *self;
        match delta {
            Delta::Move(by) => {
                let limit = if self.body { None } else { Some(FP::from_int(30_000)) };
                let shift = |v: FP, d: f64| {
                    if d == 0.0 {
                        return v;
                    }
                    let moved = fp_of_f64(d).and_then(|d| v.checked_add(d)).unwrap_or(v);
                    limit.map_or(moved, |limit| moved.max(-limit).min(limit))
                };
                next.pos = FPVec3::new(shift(self.pos.x, by[0]), shift(self.pos.y, by[1]), shift(self.pos.z, by[2]));
            }
            Delta::Turn { axis, radians } => {
                if radians.abs() < NOTHING {
                    return next;
                }
                next.rot = match self.rot {
                    Orientation::Quat(q) => {
                        let mut unit = [FP::ZERO; 3];
                        unit[axis] = FP::ONE;
                        match fp_of_f64(radians.rem_euclid(std::f64::consts::TAU)) {
                            Some(angle) => Orientation::Quat(FPQuat::from_axis_angle(FPVec3::new(unit[0], unit[1], unit[2]), angle).hamilton_mul(q).normalize_or_identity()),
                            None => self.rot,
                        }
                    }
                    Orientation::Degrees(mut degrees) => {
                        let value = [&mut degrees.x, &mut degrees.y, &mut degrees.z].into_iter().nth(axis).expect("three axes");
                        // Snapped steps arrive as radians: round off the conversion error.
                        let turned = value.to_f64() + (radians.to_degrees() * 1000.0).round() / 1000.0;
                        let wrapped = if turned.abs() > 360.0 { turned % 360.0 } else { turned };
                        *value = fp_of_f64(wrapped).unwrap_or(*value);
                        Orientation::Degrees(degrees)
                    }
                };
            }
            Delta::Scale(by) => {
                let scaled = |v: FP, factor: f64, min: f64, max: f64| if (factor - 1.0).abs() < NOTHING { v } else { fp_of_f64((v.to_f64() * factor).clamp(min, max)).unwrap_or(v) };
                let each = |v: FPVec3, min, max| FPVec3::new(scaled(v.x, by[0], min, max), scaled(v.y, by[1], min, max), scaled(v.z, by[2], min, max));
                next.size = self.size.map(|size| match size {
                    Size::Factors(v) => Size::Factors(each(v, 0.001, 1000.0)),
                    Size::Box(v) => Size::Box(each(v, 0.05, 1000.0)),
                    Size::Sphere { radius } => Size::Sphere { radius: scaled(radius, by[0], 0.05, 1000.0) },
                    Size::Capsule { half_length, radius } => {
                        // The host limits their sum to 1000.
                        let half_length = scaled(half_length, by[0], 0.05, 999.0);
                        Size::Capsule { half_length, radius: scaled(radius, by[0], 0.05, 1000.0 - half_length.to_f64()) }
                    }
                });
            }
        }
        next
    }

    /// The `(component, path, value)` edits that turn `before` into `self`.
    pub fn writes(&self, before: &Self) -> Vec<(&'static str, &'static str, Value)> {
        let transform = orr_gfx::names::TRANSFORM;
        let mut out = Vec::new();
        if self.pos != before.pos {
            let (component, path) = if self.body { (BODY, "pos") } else { (transform, "position") };
            out.push((component, path, Value::Vec3(self.pos)));
        }
        if self.rot != before.rot {
            out.push(match self.rot {
                Orientation::Quat(q) => {
                    let fields = [("x", q.x), ("y", q.y), ("z", q.z), ("w", q.w)].into_iter().map(|(n, v)| (n.into(), Value::Fixed(v))).collect();
                    (BODY, "rot", Value::Variant("unit".into(), fields))
                }
                Orientation::Degrees(v) => (transform, "rotation", Value::Vec3(v)),
            });
        }
        if self.size != before.size {
            let shape = |kind: &str, fields: Vec<(&str, Value)>| (COLLIDER, "shape", Value::Variant(kind.into(), fields.into_iter().map(|(n, v)| (n.into(), v)).collect()));
            match self.size {
                Some(Size::Factors(v)) => out.push((transform, "scale", Value::Vec3(v))),
                Some(Size::Box(v)) => out.push(shape("box", vec![("half_extents", Value::Vec3(v))])),
                Some(Size::Sphere { radius }) => out.push(shape("sphere", vec![("radius", Value::Fixed(radius))])),
                Some(Size::Capsule { half_length, radius }) => out.push(shape("capsule", vec![("half_length", Value::Fixed(half_length)), ("radius", Value::Fixed(radius))])),
                None => {}
            }
        }
        out
    }

    pub fn origin(&self) -> [f32; 3] {
        [self.pos.x, self.pos.y, self.pos.z].map(|v| v.to_f64() as f32)
    }

    /// The world directions of the handles of `tool`. Move uses world axes and scale the local
    /// axes. Rotate uses world axes for a body, and the pitch, yaw and roll axes for Euler angles.
    pub fn axes(&self, tool: Tool) -> [[f32; 3]; 3] {
        const WORLD: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let about = |axis: usize, degrees: FP| {
            let half = degrees.to_f64().to_radians() as f32 * 0.5;
            let mut q = [0.0, 0.0, 0.0, half.cos()];
            q[axis] = half.sin();
            q
        };
        match (tool, self.rot) {
            (Tool::Scale, Orientation::Quat(q)) => {
                let q = [q.x, q.y, q.z, q.w].map(|v| v.to_f64() as f32);
                WORLD.map(|axis| math3::quat_rotate(q, axis))
            }
            (Tool::Scale, Orientation::Degrees(d)) => WORLD.map(|axis| {
                let rolled = math3::quat_rotate(about(2, d.z), axis);
                math3::quat_rotate(about(1, d.y), math3::quat_rotate(about(0, d.x), rolled))
            }),
            (Tool::Rotate, Orientation::Degrees(d)) => {
                let yaw = about(1, d.y);
                [math3::quat_rotate(yaw, WORLD[0]), WORLD[1], math3::quat_rotate(yaw, math3::quat_rotate(about(0, d.x), WORLD[2]))]
            }
            _ => WORLD,
        }
    }
}
