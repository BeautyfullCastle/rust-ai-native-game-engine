//! Adding a 3D body of a chosen shape.

use orr_fp::{fp, FPVec3, FP};
use orr_reflect::Value;
use orr_remote::json::value_to_json;
use orr_sample::body3d::Body;
use serde_json::json;

use super::body::primitive;
use super::Editor;

/// What the add menu of a 3D scene can make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewBody {
    Box,
    Sphere,
    Capsule,
    Floor,
    Wall,
}

impl NewBody {
    pub const ALL: [Self; 5] = [Self::Box, Self::Sphere, Self::Capsule, Self::Floor, Self::Wall];

    pub fn label(self) -> &'static str {
        match self {
            Self::Box => "Box",
            Self::Sphere => "Sphere",
            Self::Capsule => "Capsule",
            Self::Floor => "Floor (static)",
            Self::Wall => "Wall (static)",
        }
    }

    pub(crate) fn is_static(self) -> bool {
        matches!(self, Self::Floor | Self::Wall)
    }

    /// Half the size of the box around the new body.
    pub(crate) fn half_extents(self) -> FPVec3 {
        let half = FP::HALF;
        match self {
            Self::Box | Self::Sphere => FPVec3::splat(half),
            Self::Capsule => FPVec3::new(half, FP::ONE, half),
            Self::Floor => FPVec3::new(fp!(4), fp!(0.25), fp!(4)),
            Self::Wall => FPVec3::new(fp!(2), fp!(1), fp!(0.25)),
        }
    }

    fn shape(self) -> Value {
        let half = FP::HALF;
        let boxed = || variant("box", vec![("half_extents", Value::Vec3(self.half_extents()))]);
        match self {
            Self::Box | Self::Floor | Self::Wall => boxed(),
            Self::Sphere => variant("sphere", vec![("radius", Value::Fixed(half))]),
            Self::Capsule => variant("capsule", vec![("half_length", Value::Fixed(half)), ("radius", Value::Fixed(half))]),
        }
    }
}

fn variant(kind: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Variant(kind.into(), fields.into_iter().map(|(name, value)| (name.into(), value)).collect())
}

impl Editor {
    /// Adds a sphere, capsule, box, floor or wall with its center at `pos` and selects it. A
    /// dynamic one gets mass and inertia at density 1; a floor or wall is static.
    pub fn spawn_shape(&mut self, kind: NewBody, pos: FPVec3) -> bool {
        let shape = kind.shape();
        let Some((solid, _)) = primitive(&shape) else { return false };
        let body = if kind.is_static() {
            Body::new_static(pos)
        } else {
            Body::new_dynamic(pos, &solid, FP::ONE)
        };
        self.spawn_physics(
            json!({"pos": value_to_json(&Value::Vec3(body.pos)), "kind": if kind.is_static() { "static" } else { "dynamic" },
                "inv_mass": value_to_json(&Value::Fixed(body.inv_mass)), "inv_inertia": value_to_json(&Value::Vec3(body.inv_inertia))}),
            value_to_json(&shape),
        )
    }
}
