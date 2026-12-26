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

    fn is_static(self) -> bool {
        matches!(self, Self::Floor | Self::Wall)
    }

    fn shape(self) -> Value {
        let half = FP::HALF;
        let boxed = |x, y, z| variant("box", vec![("half_extents", Value::Vec3(FPVec3::new(x, y, z)))]);
        match self {
            Self::Box => boxed(half, half, half),
            Self::Sphere => variant("sphere", vec![("radius", Value::Fixed(half))]),
            Self::Capsule => variant("capsule", vec![("half_length", Value::Fixed(half)), ("radius", Value::Fixed(half))]),
            Self::Floor => boxed(fp!(4), fp!(0.25), fp!(4)),
            Self::Wall => boxed(fp!(2), fp!(1), fp!(0.25)),
        }
    }
}

fn variant(kind: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Variant(kind.into(), fields.into_iter().map(|(name, value)| (name.into(), value)).collect())
}

impl Editor {
    /// Adds a sphere, capsule, box, floor or wall and selects it. A dynamic one starts at `pos`
    /// with mass and inertia at density 1; a floor or wall is static and stands on y = 0.
    pub fn spawn_shape(&mut self, kind: NewBody, pos: FPVec3) -> bool {
        let shape = kind.shape();
        let Some((solid, _)) = primitive(&shape) else { return false };
        let body = if kind.is_static() {
            Body::new_static(FPVec3::new(pos.x, solid.half.y, pos.z))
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
