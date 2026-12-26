//! Mass and inertia of 3D bodies, kept in step with shape and mass edits.

use orr_fp::{fp, FPVec3, FP};
use orr_reflect::{Kind, Value};
use orr_remote::json::value_to_json;
use orr_sample::body3d::{MassData, Shape};
use serde_json::{json, Value as J};

use super::{Editor, Mode, Target};
use crate::viewport3d::gizmo::{BODY, COLLIDER};


/// How the mass values of a dynamic body relate to its shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MassState {
    Matches,
    /// Inverse mass is 0.
    NoMass,
    /// Every inverse inertia is 0, so the body cannot rotate.
    Locked,
    Differs,
}

/// The mass of a dynamic body with a shape the editor knows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyMass {
    /// Rounded to 0.001; 0 without mass.
    pub mass: FP,
    pub state: MassState,
}

#[derive(Clone)]
struct Rigid {
    inv_mass: FP,
    inv_inertia: FPVec3,
    collider: Value,
}

/// The values before the first edit of a drag, and the collider it has reached.
pub(super) struct DragBase {
    gesture: u64,
    target: Target,
    before: Rigid,
    collider: Value,
}

/// The body and collider of a dynamic body, `None` for anything else.
fn rigid(body: &Value, collider: &Value) -> Option<Rigid> {
    let Some(Value::Enum(kind)) = body.field("kind") else { return None };
    let (Some(Value::Fixed(inv_mass)), Some(Value::Vec3(inv_inertia))) = (body.field("inv_mass"), body.field("inv_inertia")) else { return None };
    (kind == "dynamic").then(|| Rigid { inv_mass: *inv_mass, inv_inertia: *inv_inertia, collider: collider.clone() })
}

/// The shape of a sphere, capsule or box value within the sizes a scene accepts.
pub(super) fn primitive(shape: &Value) -> Option<(Shape, FP)> {
    let Value::Variant(kind, _) = shape else { return None };
    let size = |name| match shape_field(shape, name) {
        Some(Value::Fixed(v)) if (fp!(0.05)..=fp!(1000)).contains(v) => Some(*v),
        _ => None,
    };
    match kind.as_str() {
        "sphere" => size("radius").map(|r| (Shape::sphere(r), r)),
        "capsule" => {
            let (half_length, radius) = (size("half_length")?, size("radius")?);
            Some((Shape::capsule(half_length, radius), half_length + radius))
        }
        "box" => {
            let Some(Value::Vec3(h)) = shape_field(shape, "half_extents") else { return None };
            let fits = [h.x, h.y, h.z].iter().all(|v| (fp!(0.05)..=fp!(1000)).contains(v));
            fits.then(|| (Shape::cuboid(h.x, h.y, h.z), h.x.max(h.y).max(h.z)))
        }
        _ => None,
    }
}

fn shape_field<'a>(shape: &'a Value, name: &str) -> Option<&'a Value> {
    match shape {
        Value::Variant(_, fields) => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn close(a: FP, b: FP) -> bool {
    (a - b).abs() <= (b / 50).max(FP::from_raw(4))
}

/// `next` with 0 on the axes that are 0 in `was`.
fn keep_locked(next: FPVec3, was: FPVec3) -> FPVec3 {
    let axis = |next, was| if was == FP::ZERO { FP::ZERO } else { next };
    FPVec3::new(axis(next.x, was.x), axis(next.y, was.y), axis(next.z, was.z))
}

impl Editor {
    /// Mass data of a primitive or hull, with the density it was taken at to keep precision.
    fn solid(&self, shape: &Value) -> Option<(MassData, FP)> {
        if let Some((solid, extent)) = primitive(shape) {
            let density = match extent {
                e if e < FP::ONE => fp!(1000000),
                e if e < fp!(8) => fp!(1000),
                e if e < fp!(256) => FP::ONE,
                _ => FP::ONE / 1024,
            };
            return Some((solid.mass_data(density), density));
        }
        let Some(Value::Enum(name)) = shape_field(shape, "hull") else { return None };
        let Kind::Struct { fields, .. } = &self.types().get(COLLIDER)?.desc().kind else { return None };
        let Kind::Tagged(tagged) = &fields.iter().find(|f| f.name == "shape")?.ty.kind else { return None };
        let hull = &tagged.variants.iter().find(|v| v.name == "hull")?.fields.first()?.ty;
        let Kind::Enum { variants, .. } = &hull.kind else { return None };
        let index = variants.iter().find(|(n, _)| n == name)?.1;
        Some((orr_sample::hull_yard_game::hulls().get(u32::try_from(index).ok()?)?.mass_data(FP::ONE), FP::ONE))
    }

    /// The inverse inertia of a uniform solid of this shape and inverse mass.
    fn inertia_of(&self, shape: &Value, inv_mass: FP) -> Option<FPVec3> {
        let (solid, _) = self.solid(shape)?;
        let axis = |inertia: FP| {
            if inertia <= FP::ZERO {
                return FP::ZERO;
            }
            // Capped at the reflected range; never rounded down to a locked axis.
            (solid.mass / inertia * inv_mass).min(fp!(100000)).max(FP::from_raw(1))
        };
        Some(FPVec3::new(axis(solid.inertia.x), axis(solid.inertia.y), axis(solid.inertia.z)))
    }

    fn mass_state(&self, rigid: &Rigid) -> Option<MassState> {
        let expected = self.inertia_of(rigid.collider.field("shape")?, rigid.inv_mass)?;
        let actual = rigid.inv_inertia;
        if rigid.inv_mass <= FP::ZERO {
            return Some(MassState::NoMass);
        }
        if actual == FPVec3::ZERO {
            return Some(MassState::Locked);
        }
        // A single locked axis is on purpose.
        let fits = [(actual.x, expected.x), (actual.y, expected.y), (actual.z, expected.z)]
            .into_iter()
            .all(|(a, e)| a == FP::ZERO || close(a, e));
        Some(if fits { MassState::Matches } else { MassState::Differs })
    }

    /// The mass of the body in these component values.
    pub fn body_mass(&self, components: &[(String, Value)]) -> Option<BodyMass> {
        let get = |name| components.iter().find(|(n, _)| n == name).map(|(_, v)| v);
        let rigid = rigid(get(BODY)?, get(COLLIDER)?)?;
        let state = self.mass_state(&rigid)?;
        let mass = if rigid.inv_mass > FP::ZERO {
            let thousandths = ((FP::ONE / rigid.inv_mass).raw() * 1000 + 32768) / 65536;
            FP::from_raw((thousandths * 65536 + 500) / 1000)
        } else {
            FP::ZERO
        };
        Some(BodyMass { mass, state })
    }

    fn read_rigid(&mut self, target: &Target) -> Option<Rigid> {
        let body = self.field_of(target, BODY, "").ok()?;
        let collider = self.field_of(target, COLLIDER, "").ok()?;
        rigid(&body, &collider)
    }

    /// The values that the current edit starts from: of the drag when there is one.
    fn edit_base(&mut self, target: &Target) -> Option<DragBase> {
        let gesture = self.gesture.active();
        match self.drag_base.take() {
            Some(base) if Some(base.gesture) == gesture && base.target == *target => Some(base),
            _ => {
                let before = self.read_rigid(target)?;
                Some(DragBase { gesture: gesture.unwrap_or(0), target: target.clone(), collider: before.collider.clone(), before })
            }
        }
    }

    /// The inverse inertia to write with a collider edit, when the body's inertia followed its
    /// shape before. A game whose document already sets the mass is left to it.
    pub(super) fn inertia_after_shape_edit(&mut self, target: &Target, path: &str, value: &Value) -> Option<Value> {
        if self.mode() != Mode::Edit || self.types().get(COLLIDER)?.follow_up().is_some() {
            return None;
        }
        let mut base = self.edit_base(target)?;
        let info = self.types().get(COLLIDER)?;
        let desc = info.desc();
        let mut bytes = vec![0u8; desc.size()];
        desc.write_unranged(&mut bytes, &base.collider).ok()?;
        info.set(&mut bytes, path, value.clone()).ok()?;
        base.collider = desc.read(&bytes);
        let follows = self.mass_state(&base.before) == Some(MassState::Matches);
        let (old, new) = (base.before.collider.field("shape")?, base.collider.field("shape")?);
        // A lone edit that changes nothing is left alone.
        if old == new && !self.gesture.has_input() {
            return None;
        }
        let inertia = follows.then(|| {
            // Back at the first shape, the author's exact values return.
            if old == new {
                return Some(base.before.inv_inertia);
            }
            Some(keep_locked(self.inertia_of(new, base.before.inv_mass)?, base.before.inv_inertia))
        });
        self.drag_base = Some(base);
        inertia.flatten().map(Value::Vec3)
    }

    /// Sets the mass of the dynamic body, in one undo step. Inertia follows when it matched the
    /// shape before, or when the body had neither mass nor inertia.
    pub fn set_body_mass(&mut self, target: &Target, mass: FP) -> bool {
        if !(fp!(0.01)..=fp!(10000)).contains(&mass) {
            self.error("Mass must be from 0.01 to 10000; use kind static for a body that does not move");
            return false;
        }
        let Some(base) = self.edit_base(target) else { return false };
        let inv_mass = FP::ONE / mass;
        let unset = base.before.inv_mass == FP::ZERO && base.before.inv_inertia == FPVec3::ZERO;
        let follows = unset || self.mass_state(&base.before) == Some(MassState::Matches);
        let mut writes = vec![(BODY, "inv_mass".to_owned(), Value::Fixed(inv_mass))];
        if follows {
            let Some(next) = base.collider.field("shape").and_then(|shape| self.inertia_of(shape, inv_mass)) else { return false };
            let next = if unset { next } else { keep_locked(next, base.before.inv_inertia) };
            writes.push((BODY, "inv_inertia".to_owned(), Value::Vec3(next)));
        }
        self.drag_base = Some(base);
        self.write_fields("set mass", target, writes)
    }

    /// Sets the inertia from the shape, keeping the mass. A body without mass gets the mass of
    /// its shape at density 1. A single locked axis stays locked.
    pub fn set_inertia_from_shape(&mut self, target: &Target) -> bool {
        let Some(rigid) = self.read_rigid(target) else { return false };
        let Some(shape) = rigid.collider.field("shape") else { return false };
        let mut writes = Vec::new();
        let mut inv_mass = rigid.inv_mass;
        if inv_mass <= FP::ZERO {
            let Some((solid, density)) = self.solid(shape) else { return false };
            // Density 1, within the masses the Inspector accepts.
            inv_mass = (density / solid.mass).clamp(fp!(0.0001), fp!(100));
            writes.push((BODY, "inv_mass".to_owned(), Value::Fixed(inv_mass)));
        }
        let Some(next) = self.inertia_of(shape, inv_mass) else { return false };
        // All three at 0 is what the button unlocks.
        let next = if rigid.inv_inertia == FPVec3::ZERO { next } else { keep_locked(next, rigid.inv_inertia) };
        writes.push((BODY, "inv_inertia".to_owned(), Value::Vec3(next)));
        self.write_fields("set inertia from shape", target, writes)
    }

    /// Writes several fields as one undo step, inside a drag as part of it.
    pub(super) fn write_fields(&mut self, label: &str, target: &Target, writes: Vec<(&str, String, Value)>) -> bool {
        if self.is_viewer() || !self.can_mutate() || self.previewing().is_some() {
            self.error(format!("{label}: the document is read-only"));
            return false;
        }
        let params = |component: &str, path: &str, value: &Value| json!({"entity": target.param(), "component": component, "path": path, "value": value_to_json(value)});
        if self.gesture.has_input() {
            return writes.iter().all(|(component, path, value)| {
                self.queue_gesture_edit(format!("set {component}.{path}"), "world.patch", params(component, path, value))
            });
        }
        if self.gesture.busy() {
            self.error("an edit is still pending; wait before changing another field");
            return false;
        }
        if let Err(e) = self.call("tx.begin", json!({"label": label})) {
            self.error(format!("{label}: {e}"));
            return false;
        }
        let result = writes
            .iter()
            .try_for_each(|(component, path, value)| self.call("world.patch", params(component, path, value)).map(drop))
            .and_then(|()| self.call("tx.commit", J::Null));
        match result {
            Ok(committed) => {
                self.mark_committed_edit(&committed);
                true
            }
            Err(e) => {
                let _ = self.call("tx.rollback", J::Null);
                self.error(format!("{label}: {e}"));
                self.mark_changed();
                false
            }
        }
    }
}
