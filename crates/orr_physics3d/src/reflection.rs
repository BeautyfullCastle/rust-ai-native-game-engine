//! Scene-file and editor views of the 3D physics state.
//!
//! Runtime fields, cache handles, and padding are deliberately omitted. The
//! collision shape is a small tagged value rather than the raw solver layout.

use core::mem::{offset_of, size_of};

use orr_ecs::Frame;
use orr_fp::{FP, FPQuat, FPVec3, fp};
use orr_reflect::{
    FieldDesc, IntKind, Reflect, TaggedDesc, TypeDesc, TypeRegistry, Unit, Value, VariantDesc, ViewField,
};

use crate::{
    HullSet, SHAPE_HULL, BODY_DYNAMIC, BODY_KINEMATIC, BODY_STATIC, Body, COLLIDER_SENSOR, Collider, ContactCache, JOINT_BALL, JOINT_HINGE,
    JOINT_LIMIT, JOINT_MOTOR, JOINT_PRISMATIC, JOINT_ROD, JOINT_ROPE, JOINT_SPRING, Joint, PhysicsConfig, PhysicsState, SHAPE_BOX,
    SHAPE_CAPSULE, SHAPE_SPHERE, Shape,
};

const POSITION_RANGE: &str = "-30000..=30000";
const SHAPE_RANGE: &str = "0.05..=1000";
const SHAPE_HALF_RANGE: &str = "0.05..=1000";

fn fixed(value: FP) -> Value {
    Value::Fixed(value)
}

fn vec3(value: FPVec3) -> Value {
    Value::Vec3(value)
}

fn field<'a>(fields: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    fields
        .iter()
        .find(|(field_name, _)| field_name == name)
        .map(|(_, value)| value)
}

fn get_fixed(fields: &[(String, Value)], name: &str) -> Result<FP, String> {
    match field(fields, name) {
        Some(Value::Fixed(value)) => Ok(*value),
        _ => Err(format!("{name}: expected a fixed-point number")),
    }
}

fn get_vec3(fields: &[(String, Value)], name: &str) -> Result<FPVec3, String> {
    match field(fields, name) {
        Some(Value::Vec3(value)) => Ok(*value),
        _ => Err(format!("{name}: expected a vec3")),
    }
}

fn unknown_shape() -> Value {
    Value::Variant("unknown".into(), Vec::new())
}

fn read_shape(bytes: &[u8]) -> Value {
    let shape: Shape = bytemuck::pod_read_unaligned(bytes);
    match shape.kind {
        SHAPE_SPHERE if shape.radius > FP::ZERO && shape.radius <= fp!(1000) => {
            let canonical = Shape::sphere(shape.radius);
            if bytemuck::bytes_of(&canonical) == bytemuck::bytes_of(&shape) {
                Value::Variant(
                    "sphere".into(),
                    vec![("radius".into(), fixed(shape.radius))],
                )
            } else {
                unknown_shape()
            }
        }
        SHAPE_CAPSULE
            if shape.radius > FP::ZERO
                && shape.half.x == FP::ZERO
                && shape.half.z == FP::ZERO
                && shape.half.y > FP::ZERO =>
        {
            let canonical = Shape::capsule(shape.half.y, shape.radius);
            if bytemuck::bytes_of(&canonical) == bytemuck::bytes_of(&shape) {
                Value::Variant(
                    "capsule".into(),
                    vec![
                        ("half_length".into(), fixed(shape.half.y)),
                        ("radius".into(), fixed(shape.radius)),
                    ],
                )
            } else {
                unknown_shape()
            }
        }
        SHAPE_BOX
            if shape.radius == FP::ZERO
                && shape.half.x > FP::ZERO
                && shape.half.y > FP::ZERO
                && shape.half.z > FP::ZERO =>
        {
            let canonical = Shape::cuboid(shape.half.x, shape.half.y, shape.half.z);
            if bytemuck::bytes_of(&canonical) == bytemuck::bytes_of(&shape) {
                Value::Variant(
                    "box".into(),
                    vec![("half_extents".into(), vec3(shape.half))],
                )
            } else {
                unknown_shape()
            }
        }
        _ => unknown_shape(),
    }
}

fn write_shape(bytes: &mut [u8], value: &Value) -> Result<(), String> {
    let Value::Variant(kind, fields) = value else {
        return Err("expected a collision shape".into());
    };
    let shape = match kind.as_str() {
        "sphere" => {
            let radius = get_fixed(fields, "radius")?;
            if radius < fp!(0.05) || radius > fp!(1000) {
                return Err("radius: must be in 0.05..=1000".into());
            }
            Shape::sphere(radius)
        }
        "capsule" => {
            let half_length = get_fixed(fields, "half_length")?;
            let radius = get_fixed(fields, "radius")?;
            if half_length < fp!(0.05) {
                return Err("half_length: must be in 0.05..=1000".into());
            }
            if radius < fp!(0.05) || radius > fp!(1000) {
                return Err("radius: must be in 0.05..=1000".into());
            }
            if half_length + radius > fp!(1000) {
                return Err("half_length: half_length + radius must be at most 1000".into());
            }
            Shape::capsule(half_length, radius)
        }
        "box" => {
            let half = get_vec3(fields, "half_extents")?;
            if half.x < fp!(0.05) || half.y < fp!(0.05) || half.z < fp!(0.05) {
                return Err("half_extents: every half extent must be in 0.05..=1000".into());
            }
            if half.x > fp!(1000) || half.y > fp!(1000) || half.z > fp!(1000) {
                return Err("half_extents: every half extent must be at most 1000".into());
            }
            Shape::cuboid(half.x, half.y, half.z)
        }
        other => return Err(format!("unknown collision shape kind '{other}'")),
    };
    bytes.copy_from_slice(bytemuck::bytes_of(&shape));
    Ok(())
}

/// The hulls an editor may choose for a collider, with their names.
pub trait HullCatalog: 'static {
    /// Name of each hull, by index in [`HullCatalog::hulls`].
    const NAMES: &'static [&'static str];
    /// The same set the physics system collides with.
    fn hulls() -> &'static HullSet;
}

fn read_hull_shape<C: HullCatalog>(bytes: &[u8]) -> Value {
    let shape: Shape = bytemuck::pod_read_unaligned(bytes);
    let known = C::hulls()
        .shape(shape.hull)
        .filter(|canonical| bytemuck::bytes_of(canonical) == bytemuck::bytes_of(&shape));
    match known.and(C::NAMES.get(shape.hull as usize)) {
        Some(name) => Value::Variant("hull".into(), vec![("hull".into(), Value::Enum((*name).into()))]),
        None => read_shape(bytes),
    }
}

fn write_hull_shape<C: HullCatalog>(bytes: &mut [u8], value: &Value) -> Result<(), String> {
    let Value::Variant(kind, fields) = value else {
        return Err("expected a collision shape".into());
    };
    if kind != "hull" {
        return write_shape(bytes, value);
    }
    let Some(Value::Enum(name)) = field(fields, "hull") else {
        return Err("hull: expected a hull name".into());
    };
    let shape = C::NAMES
        .iter()
        .position(|known| known == name)
        .and_then(|index| C::hulls().shape(index as u32))
        .ok_or_else(|| format!("hull: '{name}' is not in the hull set ({})", C::NAMES.join(", ")))?;
    bytes.copy_from_slice(bytemuck::bytes_of(&shape));
    Ok(())
}

/// A changed shape gives the body the mass and inertia of that shape at density 1.
fn shape_mass<C: HullCatalog>(old: &Value, new: &Value) -> Vec<(&'static str, &'static str, Value)> {
    let shape_of = |value: &Value| match value {
        Value::Struct(fields) => field(fields, "shape").cloned(),
        _ => None,
    };
    let Some(changed) = shape_of(new).filter(|shape| shape_of(old).as_ref() != Some(shape)) else {
        return Vec::new();
    };
    let mut bytes = [0; size_of::<Shape>()];
    if write_hull_shape::<C>(&mut bytes, &changed).is_err() {
        return Vec::new();
    }
    let shape: Shape = bytemuck::pod_read_unaligned(&bytes);
    let mass = match shape.kind {
        SHAPE_HULL => match C::hulls().get(shape.hull) {
            Some(hull) => hull.mass_data(FP::ONE),
            None => return Vec::new(),
        },
        _ => shape.mass_data(FP::ONE),
    };
    // Clamped to the reflected ranges of `Body`.
    let body = Body::from_mass(FPVec3::ZERO, mass);
    let inertia = body.inv_inertia;
    let limit = fp!(100000);
    vec![
        ("orr_physics3d::Body", "inv_mass", fixed(body.inv_mass.min(fp!(1000)))),
        (
            "orr_physics3d::Body",
            "inv_inertia",
            vec3(FPVec3::new(inertia.x.min(limit), inertia.y.min(limit), inertia.z.min(limit))),
        ),
    ]
}

fn read_quat(bytes: &[u8]) -> Value {
    let q: FPQuat = bytemuck::pod_read_unaligned(bytes);
    Value::Variant(
        "unit".into(),
        vec![
            ("x".into(), fixed(q.x)),
            ("y".into(), fixed(q.y)),
            ("z".into(), fixed(q.z)),
            ("w".into(), fixed(q.w)),
        ],
    )
}

fn write_quat(bytes: &mut [u8], value: &Value) -> Result<(), String> {
    let Value::Variant(kind, fields) = value else {
        return Err("expected a unit quaternion".into());
    };
    if kind != "unit" {
        return Err("expected quaternion kind 'unit'".into());
    }
    let q = FPQuat::new(
        get_fixed(fields, "x")?,
        get_fixed(fields, "y")?,
        get_fixed(fields, "z")?,
        get_fixed(fields, "w")?,
    );
    let tolerance = fp!(0.001);
    let norm_sq = q.length_sq();
    if norm_sq < FP::ONE - tolerance || norm_sq > FP::ONE + tolerance {
        return Err(
            "rot: quaternion must have unit length (squared length within 0.001 of 1)".into(),
        );
    }
    bytes.copy_from_slice(bytemuck::bytes_of(&q));
    Ok(())
}

fn shape_desc() -> TypeDesc {
    TypeDesc::tagged(shape_view()).with_doc("Collision geometry in body-local space; derived solver fields are kept internal.")
}

fn hull_shape_desc<C: HullCatalog>() -> TypeDesc {
    let names: Vec<(&str, u64)> = C::NAMES.iter().copied().zip(0..).collect();
    let mut view = shape_view();
    view.variants.push(VariantDesc {
        name: "hull".into(),
        doc: "A convex hull of the game's hull set.".into(),
        fields: vec![ViewField::new("hull", TypeDesc::enumeration(4, &names), "Name of the hull.")],
        default: C::NAMES.first().map(|name| ("hull".into(), Value::Enum((*name).into()))).into_iter().collect(),
    });
    view.read = read_hull_shape::<C>;
    view.write = write_hull_shape::<C>;
    TypeDesc::tagged(view).with_doc("Collision geometry in body-local space; derived solver fields are kept internal.")
}

fn shape_view() -> TaggedDesc {
    let size = || TypeDesc::fixed().with_range_str(SHAPE_RANGE);
    let half_extents = TypeDesc::vec3().with_range_str(SHAPE_HALF_RANGE);
    TaggedDesc {
        size: size_of::<Shape>(),
        variants: vec![
            VariantDesc {
                name: "sphere".into(),
                doc: "A sphere centered on the body's origin.".into(),
                fields: vec![ViewField::new("radius", size(), "Radius in 0.05..=1000.")],
                default: vec![("radius".into(), fixed(fp!(0.5)))],
            },
            VariantDesc {
                name: "capsule".into(),
                doc: "A capsule whose center segment follows the body's local y axis.".into(),
                fields: vec![
                    ViewField::new(
                        "half_length",
                        TypeDesc::fixed().with_range_str(SHAPE_HALF_RANGE),
                        "Half the segment length in 0.05..=1000.",
                    ),
                    ViewField::new(
                        "radius",
                        size(),
                        "Radius in 0.05..=1000; half_length + radius must be at most 1000.",
                    ),
                ],
                default: vec![
                    ("half_length".into(), fixed(fp!(0.5))),
                    ("radius".into(), fixed(fp!(0.25))),
                ],
            },
            VariantDesc {
                name: "box".into(),
                doc: "An oriented box centered on the body's origin.".into(),
                fields: vec![ViewField::new(
                    "half_extents",
                    half_extents,
                    "Positive half extents, each at most 1000.",
                )],
                default: vec![(
                    "half_extents".into(),
                    vec3(FPVec3::new(fp!(0.5), fp!(0.5), fp!(0.5))),
                )],
            },
        ],
        read: read_shape,
        write: write_shape,
    }
}

fn quat_desc() -> TypeDesc {
    let component = || TypeDesc::fixed().with_range_str("-1..=1");
    TypeDesc::tagged(TaggedDesc {
        size: size_of::<FPQuat>(),
        variants: vec![VariantDesc {
            name: "unit".into(),
            doc: "Scene form: {kind: unit, x, y, z, w}. A normalized quaternion in x, y, z, w order.".into(),
            fields: vec![
                ViewField::new("x", component(), "Unit quaternion x component."),
                ViewField::new("y", component(), "Unit quaternion y component."),
                ViewField::new("z", component(), "Unit quaternion z component."),
                ViewField::new("w", component(), "Unit quaternion scalar component."),
            ],
            default: vec![
                ("x".into(), fixed(FP::ZERO)),
                ("y".into(), fixed(FP::ZERO)),
                ("z".into(), fixed(FP::ZERO)),
                ("w".into(), fixed(FP::ONE)),
            ],
        }],
        read: read_quat,
        write: write_quat,
    })
    .with_doc("Scene form {kind: unit, x, y, z, w}; Q48.16 normalized quaternion with squared length within 0.001 of 1.")
}

impl Reflect for Shape {
    fn describe() -> TypeDesc {
        shape_desc()
    }

    fn default_value() -> Self {
        Shape::sphere(fp!(0.5))
    }
}

impl Reflect for Body {
    fn describe() -> TypeDesc {
        TypeDesc::structure(
            size_of::<Body>(),
            vec![
                FieldDesc::new(
                    "pos",
                    offset_of!(Body, pos),
                    TypeDesc::vec3().with_range_str(POSITION_RANGE),
                )
                .with_doc("World position of the center of mass."),
                FieldDesc::new("rot", offset_of!(Body, rot), quat_desc())
                    .with_doc("World orientation."),
                FieldDesc::new(
                    "vel",
                    offset_of!(Body, vel),
                    TypeDesc::vec3().with_range_str("-500..=500"),
                )
                .with_doc("Linear velocity in units per second."),
                FieldDesc::new(
                    "omega",
                    offset_of!(Body, omega),
                    TypeDesc::vec3().with_range_str("-60..=60"),
                )
                .with_doc("Angular velocity in radians per second.")
                .with_unit(Unit::RadiansPerSecond),
                FieldDesc::new(
                    "inv_mass",
                    offset_of!(Body, inv_mass),
                    TypeDesc::fixed().with_range_str("0..=1000"),
                )
                .with_doc("Inverse mass; ignored unless kind is dynamic."),
                FieldDesc::new(
                    "inv_inertia",
                    offset_of!(Body, inv_inertia),
                    TypeDesc::vec3().with_range_str("0..=100000"),
                )
                .with_doc("Inverse principal inertia; ignored unless kind is dynamic."),
                FieldDesc::new(
                    "linear_damping",
                    offset_of!(Body, linear_damping),
                    TypeDesc::fixed().with_range_str("0..=100"),
                )
                .with_doc("Per-second linear velocity damping."),
                FieldDesc::new(
                    "angular_damping",
                    offset_of!(Body, angular_damping),
                    TypeDesc::fixed().with_range_str("0..=100"),
                )
                .with_doc("Per-second angular velocity damping."),
                FieldDesc::new(
                    "kind",
                    offset_of!(Body, kind),
                    TypeDesc::enumeration(
                        4,
                        &[
                            ("static", BODY_STATIC as u64),
                            ("dynamic", BODY_DYNAMIC as u64),
                            ("kinematic", BODY_KINEMATIC as u64),
                        ],
                    ),
                )
                .with_doc("Whether the body is static, dynamic or kinematic."),
            ],
        )
        .with_doc("Rigid body state. Sleep and island bookkeeping are maintained by the solver.")
    }

    fn default_value() -> Self {
        Body::new_static(FPVec3::ZERO)
    }
}

fn collider_desc(shape: TypeDesc) -> TypeDesc {
    TypeDesc::structure(
        size_of::<Collider>(),
        vec![
            FieldDesc::new("shape", offset_of!(Collider, shape), shape)
                .with_doc("Local collision geometry."),
            FieldDesc::new(
                "restitution",
                offset_of!(Collider, restitution),
                TypeDesc::fixed().with_range_str("0..=1"),
            )
            .with_doc("Bounciness."),
            FieldDesc::new(
                "friction",
                offset_of!(Collider, friction),
                TypeDesc::fixed().with_range_str("0..=100"),
            )
            .with_doc("Coulomb friction coefficient."),
            FieldDesc::new(
                "layer",
                offset_of!(Collider, layer),
                TypeDesc::int(IntKind::U32),
            )
            .with_doc("Collision layer bits."),
            FieldDesc::new(
                "mask",
                offset_of!(Collider, mask),
                TypeDesc::int(IntKind::U32),
            )
            .with_doc("Collision mask bits."),
        ],
    )
    .with_doc("Collision shape and material. Reserved flags and padding are kept internal.")
}

impl Reflect for Collider {
    fn describe() -> TypeDesc {
        collider_desc(shape_desc())
    }

    fn default_value() -> Self {
        Collider::new(Shape::sphere(fp!(0.5)))
    }
}

impl Reflect for PhysicsConfig {
    fn describe() -> TypeDesc {
        TypeDesc::structure(
            size_of::<PhysicsConfig>(),
            vec![
                FieldDesc::new(
                    "gravity",
                    offset_of!(PhysicsConfig, gravity),
                    TypeDesc::vec3().with_range_str("-10000..=10000"),
                ),
                FieldDesc::new(
                    "dt",
                    offset_of!(PhysicsConfig, dt),
                    TypeDesc::fixed().with_range_str("0.0001..=1"),
                ),
                FieldDesc::new(
                    "baumgarte",
                    offset_of!(PhysicsConfig, baumgarte),
                    TypeDesc::fixed().with_range_str("0..=1"),
                ),
                FieldDesc::new(
                    "linear_slop",
                    offset_of!(PhysicsConfig, linear_slop),
                    TypeDesc::fixed().with_range_str("0..=1"),
                ),
                FieldDesc::new(
                    "contact_margin",
                    offset_of!(PhysicsConfig, contact_margin),
                    TypeDesc::fixed().with_range_str("0..=10"),
                ),
                FieldDesc::new(
                    "restitution_threshold",
                    offset_of!(PhysicsConfig, restitution_threshold),
                    TypeDesc::fixed().with_range_str("0..=1000"),
                ),
                FieldDesc::new(
                    "max_correction_speed",
                    offset_of!(PhysicsConfig, max_correction_speed),
                    TypeDesc::fixed().with_range_str("0..=1000"),
                ),
                FieldDesc::new(
                    "max_linear_speed",
                    offset_of!(PhysicsConfig, max_linear_speed),
                    TypeDesc::fixed().with_range_str("0..=10000"),
                ),
                FieldDesc::new(
                    "max_angular_speed",
                    offset_of!(PhysicsConfig, max_angular_speed),
                    TypeDesc::fixed().with_range_str("0..=1000"),
                )
                .with_unit(Unit::RadiansPerSecond),
                FieldDesc::new(
                    "velocity_iterations",
                    offset_of!(PhysicsConfig, velocity_iterations),
                    TypeDesc::int(IntKind::U32).with_range_str("1..=64"),
                ),
                FieldDesc::new(
                    "substeps",
                    offset_of!(PhysicsConfig, substeps),
                    TypeDesc::int(IntKind::U32).with_range_str("1..=64"),
                ),
                FieldDesc::new(
                    "sleep_ticks",
                    offset_of!(PhysicsConfig, sleep_ticks),
                    TypeDesc::int(IntKind::U32).with_range_str("0..=1000000"),
                ),
                FieldDesc::new(
                    "sleep_linear_speed",
                    offset_of!(PhysicsConfig, sleep_linear_speed),
                    TypeDesc::fixed().with_range_str("0..=100"),
                ),
                FieldDesc::new(
                    "sleep_angular_speed",
                    offset_of!(PhysicsConfig, sleep_angular_speed),
                    TypeDesc::fixed().with_range_str("0..=100"),
                )
                .with_unit(Unit::RadiansPerSecond),
            ],
        )
        .with_doc("Deterministic 3D solver settings stored in the simulation frame.")
    }

    fn default_value() -> Self {
        PhysicsConfig::default()
    }
}

impl Reflect for PhysicsState {
    fn describe() -> TypeDesc {
        TypeDesc::structure(
            size_of::<PhysicsState>(),
            vec![FieldDesc::new(
                "config",
                offset_of!(PhysicsState, config),
                PhysicsConfig::describe(),
            )
            .with_doc(
                "Solver settings. The warm-start cache handle is initialized by the physics hook.",
            )],
        )
        .with_doc("3D physics singleton. The rollback-safe contact cache is runtime state.")
    }

    fn default_value() -> Self {
        PhysicsState {
            config: PhysicsConfig::default(),
            contacts: orr_ecs::FrameList::<ContactCache>::NONE,
        }
    }
}

fn init_physics_state(frame: &mut Frame, present: bool) {
    let config = if present {
        frame.singleton::<PhysicsState>().config
    } else {
        PhysicsConfig::default()
    };
    crate::init(frame, config);
}

/// Wide enough for a prismatic joint's slide in meters; a hinge angle stays below pi in the solver.
const LIMIT_RANGE: &str = "-1000..=1000";

impl Reflect for Joint {
    fn describe() -> TypeDesc {
        let vec3 = |range| TypeDesc::vec3().with_range_str(range);
        let fixed = |range| TypeDesc::fixed().with_range_str(range);
        TypeDesc::structure(
            size_of::<Joint>(),
            vec![
                FieldDesc::new("a", offset_of!(Joint, a), TypeDesc::entity()).with_doc("The first body."),
                FieldDesc::new("b", offset_of!(Joint, b), TypeDesc::entity()).with_doc("The second body."),
                FieldDesc::new("anchor_a", offset_of!(Joint, anchor_a), vec3("-1000..=1000"))
                    .with_doc("Anchor on a, in a's own frame (from its center of mass, unrotated)."),
                FieldDesc::new("anchor_b", offset_of!(Joint, anchor_b), vec3("-1000..=1000"))
                    .with_doc("Anchor on b, in b's own frame."),
                FieldDesc::new("length", offset_of!(Joint, length), fixed("0..=1000"))
                    .with_doc("Distance between the anchors of a rod, or the most of a rope."),
                FieldDesc::new(
                    "kind",
                    offset_of!(Joint, kind),
                    TypeDesc::enumeration(
                        4,
                        &[
                            ("ball", JOINT_BALL as u64),
                            ("rod", JOINT_ROD as u64),
                            ("rope", JOINT_ROPE as u64),
                            ("hinge", JOINT_HINGE as u64),
                            ("prismatic", JOINT_PRISMATIC as u64),
                            ("spring", JOINT_SPRING as u64),
                        ],
                    ),
                )
                .with_doc("What the joint keeps: anchors together, a distance, a most distance, a hinge, a slide along one axis, or a soft distance."),
                FieldDesc::new(
                    "flags",
                    offset_of!(Joint, flags),
                    TypeDesc::flags(4, &[("motor", JOINT_MOTOR as u64), ("limit", JOINT_LIMIT as u64)]),
                )
                .with_doc("A hinge's or slide's motor and limits; a ball joint's swing and twist limits."),
                FieldDesc::new("axis_a", offset_of!(Joint, axis_a), vec3("-1..=1"))
                    .with_doc("Hinge axis, slide axis, or a limited ball joint's axis, in a's own frame."),
                FieldDesc::new("lower", offset_of!(Joint, lower), fixed(LIMIT_RANGE))
                    .with_doc("Lowest hinge angle or ball joint twist in radians, or slide in meters, from the pose at the first step.")
                    .with_unit_for(Unit::Radians, &["hinge", "ball"]),
                FieldDesc::new("upper", offset_of!(Joint, upper), fixed(LIMIT_RANGE))
                    .with_doc("Highest hinge angle or ball joint twist in radians, or slide in meters.")
                    .with_unit_for(Unit::Radians, &["hinge", "ball"]),
                FieldDesc::new("motor_speed", offset_of!(Joint, motor_speed), fixed("-100..=100"))
                    .with_doc("Turn rate in radians per second a hinge motor aims for, or slide speed of a slide motor. A spring's frequency in hertz; 0 is rigid like a rod.")
                    .with_unit_for(Unit::RadiansPerSecond, &["hinge"]),
                FieldDesc::new("max_motor_torque", offset_of!(Joint, max_motor_torque), fixed("0..=100000"))
                    .with_doc("Largest torque the motor applies, or force for a slide motor. A spring's damping ratio: 0 never settles, 1 settles without overshoot."),
                FieldDesc::new("swing", offset_of!(Joint, swing), fixed("0..=3.1415"))
                    .with_doc("Largest angle in radians between the axes of a limited ball joint.")
                    .with_unit(Unit::Radians),
            ],
        )
        .with_doc("A joint between two bodies, on an entity of its own. The axis in b's frame and the zero angle are recorded from the poses at the first step.")
    }

    fn default_value() -> Self {
        Joint {
            axis_a: FPVec3::new(FP::ZERO, FP::ONE, FP::ZERO),
            length: FP::ONE,
            lower: -FP::ONE,
            upper: FP::ONE,
            swing: fp!(0.8),
            ..Joint::new(JOINT_BALL, orr_ecs::Entity::NONE, orr_ecs::Entity::NONE, FPVec3::ZERO, FPVec3::ZERO, FP::ZERO)
        }
    }
}

/// Registers [`Joint`] for scene files, the inspector and the `orr` command.
/// Call it in a game that calls [`crate::register_joints`].
pub fn register_joints_reflect(types: &mut TypeRegistry) {
    types.register_component::<Joint>("orr_physics3d::Joint");
}

/// Registers reflected 3D physics types using the same names as [`crate::register`].
///
/// Baking a scene initializes the persistent contact cache and preserves an
/// authored solver configuration, matching [`crate::init`].
pub fn register_reflect(types: &mut TypeRegistry) {
    types.register_component::<Body>("orr_physics3d::Body");
    types.register_component::<Collider>("orr_physics3d::Collider");
    types.register_singleton_with_init::<PhysicsState>(
        "orr_physics3d::PhysicsState",
        init_physics_state,
    );
}

/// [`register_reflect`] for a game with convex hulls: `Collider.shape` also offers
/// `{kind: hull, hull: <name>}`, and a changed shape sets the body's mass and inertia.
/// Only the schema of a game that calls this differs.
pub fn register_reflect_with_hulls<C: HullCatalog>(types: &mut TypeRegistry) {
    register_reflect(types);
    types.override_desc("orr_physics3d::Collider", collider_desc(hull_shape_desc::<C>()), shape_mass::<C>);
}

/// Adds an on/off `sensor` field to `Collider`, for a game that calls
/// [`crate::register_sensors`]. Call it after [`register_reflect`] or
/// [`register_reflect_with_hulls`], which replace the descriptor. Other games keep their schema.
pub fn register_sensors_reflect(types: &mut TypeRegistry) {
    let field = FieldDesc::new("sensor", offset_of!(Collider, flags), TypeDesc::bit(4, u64::from(COLLIDER_SENSOR)))
        .with_doc("Reports what overlaps it and lets everything through.");
    types.add_field("orr_physics3d::Collider", field);
}

#[cfg(test)]
mod tests {
    use super::*;
    use orr_ecs::{ComponentRegistryBuilder, FrameList};
    use orr_reflect::{Scene, SceneIndex};

    struct NoHulls;

    impl HullCatalog for NoHulls {
        const NAMES: &'static [&'static str] = &[];

        fn hulls() -> &'static HullSet {
            static EMPTY: std::sync::LazyLock<HullSet> = std::sync::LazyLock::new(|| HullSet::new(Vec::new()));
            &EMPTY
        }
    }

    #[test]
    fn the_sensor_field_is_opt_in_and_composes_with_hulls() {
        let collider = |types: &TypeRegistry| types.get("orr_physics3d::Collider").unwrap().clone();
        let names = |types: &TypeRegistry| collider(types).fields().iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        let mut plain = TypeRegistry::new();
        register_reflect(&mut plain);
        assert_eq!(names(&plain), ["shape", "restitution", "friction", "layer", "mask"]);

        let mut both = TypeRegistry::new();
        register_reflect_with_hulls::<NoHulls>(&mut both);
        register_sensors_reflect(&mut both);
        assert_eq!(names(&both), ["shape", "restitution", "friction", "layer", "mask", "sensor"]);
        assert!(collider(&both).follow_up().is_some(), "the mass follow-up of the hulls stays");
        let kinds = |types: &TypeRegistry| format!("{:?}", collider(types).fields()[0].ty);
        assert!(kinds(&both).contains("hull"));
        assert!(!both.legacy_json_schema().is_empty() && both.legacy_json_schema().contains("\"sensor\""));
        assert!(!plain.legacy_json_schema().contains("\"sensor\""));

        let other = 1 << 7;
        let mut bytes = bytemuck::bytes_of(&Collider { flags: other, ..Collider::new(Shape::sphere(FP::ONE)) }).to_vec();
        let info = collider(&both);
        info.set(&mut bytes, "sensor", Value::Bool(true)).unwrap();
        assert_eq!(bytemuck::pod_read_unaligned::<Collider>(&bytes).flags, other | COLLIDER_SENSOR);
        assert_eq!(info.get(&bytes, "sensor").unwrap(), Value::Bool(true));
        info.set(&mut bytes, "sensor", Value::Bool(false)).unwrap();
        assert_eq!(bytemuck::pod_read_unaligned::<Collider>(&bytes).flags, other);
    }

    fn nonempty_target() -> (TypeRegistry, Frame, u32) {
        let mut builder = ComponentRegistryBuilder::new();
        crate::register(&mut builder);
        let mut target = Frame::new(builder.build());
        let config = PhysicsConfig {
            gravity: FPVec3::new(fp!(1), fp!(-4), fp!(2)),
            substeps: 6,
            ..PhysicsConfig::default()
        };
        crate::init(&mut target, config);
        let contacts = target.singleton::<PhysicsState>().contacts;
        target.list_push(
            contacts,
            ContactCache {
                a: 2,
                b: 7,
                id: 19,
                squeezed: 0,
                normal_impulse: fp!(0.25),
                tangent_impulse: FPVec3::new(fp!(1), fp!(2), fp!(3)),
            },
        );
        let sentinel = crate::spawn_body(
            &mut target,
            Body::new_static(FPVec3::new(fp!(3), fp!(4), fp!(5))),
            Collider::new(Shape::sphere(fp!(0.5))),
        );
        let freed = target.spawn();
        assert!(target.despawn(freed));
        target.set_tick(23);

        assert_eq!(target.singleton::<PhysicsState>().config, config);
        assert_eq!(target.list(contacts).len(), 1);
        assert!(target.get::<Body>(sentinel).is_some());
        assert!(!target.exists(freed));

        let mut types = TypeRegistry::new();
        register_reflect(&mut types);
        (types, target, freed.index)
    }

    fn collider_fields_mut(scene: &mut Scene) -> &mut Vec<(String, Value)> {
        let value = scene
            .entities
            .values_mut()
            .find_map(|entity| {
                entity
                    .components
                    .iter_mut()
                    .find(|(name, _)| name == "orr_physics3d::Collider")
                    .map(|(_, value)| value)
            })
            .expect("the target scene has a collider");
        match value {
            Value::Struct(fields) => fields,
            other => panic!("Collider is not a struct: {other:?}"),
        }
    }

    fn body_fields_mut(scene: &mut Scene) -> &mut Vec<(String, Value)> {
        let value = scene
            .entities
            .values_mut()
            .find_map(|entity| {
                entity
                    .components
                    .iter_mut()
                    .find(|(name, _)| name == "orr_physics3d::Body")
                    .map(|(_, value)| value)
            })
            .expect("the target scene has a body");
        match value {
            Value::Struct(fields) => fields,
            other => panic!("Body is not a struct: {other:?}"),
        }
    }

    fn assert_invalid_scene_load_preserves_target(
        mutate: fn(&mut Scene),
        guard_message: &str,
    ) {
        fn load(
            text: &str,
            types: &TypeRegistry,
            target: &mut Frame,
        ) -> Result<SceneIndex, String> {
            Scene::parse(text, types)
                .map_err(|error| format!("parse: {error}"))
                .and_then(|scene| {
                    scene
                        .bake(types, target)
                        .map_err(|error| format!("bake: {error}"))
                })
        }

        let (types, mut target, freed_index) = nonempty_target();
        let valid_scene = Scene::unbake(&types, &target, None).unwrap();
        let valid_yaml = valid_scene.to_yaml();
        let mut invalid_scene = valid_scene.clone();
        mutate(&mut invalid_scene);
        let invalid_yaml = invalid_scene.to_yaml();

        let original = target.clone();
        let before_bytes = original.to_bytes();
        let before_checksum = original.checksum();
        let error = load(&invalid_yaml, &types, &mut target).unwrap_err();
        assert!(
            error.starts_with("parse: "),
            "invalid YAML must be rejected by Scene::parse before bake, got: {error}"
        );
        assert!(
            error.contains(guard_message),
            "parse should report the custom guard {guard_message:?}, got: {error}"
        );
        assert_eq!(
            target.to_bytes(),
            before_bytes,
            "a rejected load must not touch frame bytes"
        );
        assert_eq!(
            target.checksum(),
            before_checksum,
            "a rejected load must not alter frame state"
        );

        let mut expected = original.clone();
        let expected_index = Scene::parse(&valid_yaml, &types)
            .unwrap()
            .bake(&types, &mut expected)
            .unwrap();
        let actual_index = load(&valid_yaml, &types, &mut target).unwrap();
        assert_eq!(
            actual_index, expected_index,
            "failed loads preserve allocation identity"
        );
        assert_eq!(
            actual_index.iter().next().unwrap().1.index,
            freed_index,
            "the subsequent valid load reuses the original freed slot"
        );
        assert_eq!(target.to_bytes(), expected.to_bytes());
        assert_eq!(target.checksum(), expected.checksum());
    }

    #[test]
    fn body_descriptor_round_trips_layout_and_hides_runtime_words() {
        let mut body = Body::new_dynamic(
            FPVec3::new(fp!(1), fp!(2), fp!(3)),
            &Shape::sphere(fp!(0.5)),
            FP::ONE,
        )
        .with_rotation(FPQuat::new(fp!(0.1), fp!(0.2), fp!(0.3), fp!(0.9)).normalize());
        body.sleep = 7;
        body.island = 11;
        body._pad = u32::MAX;

        let desc = Body::describe();
        assert_eq!(desc.size(), size_of::<Body>());
        let value = desc.read(bytemuck::bytes_of(&body));
        assert!(value.field("sleep").is_none());
        assert!(value.field("island").is_none());
        assert!(value.field("_pad").is_none());
        assert_eq!(
            value.field("rot").and_then(|q| q.field("w")),
            Some(&Value::Fixed(body.rot.w))
        );

        let mut bytes = bytemuck::bytes_of(&body).to_vec();
        desc.write(&mut bytes, &value).unwrap();
        assert_eq!(desc.read(&bytes), value);
        let restored: Body = bytemuck::pod_read_unaligned(&bytes);
        assert_eq!(restored.pos, body.pos);
        assert_eq!(restored.rot, body.rot);
    }

    #[test]
    fn quaternion_descriptor_requires_unit_length_and_preserves_valid_rotations() {
        let desc = quat_desc();
        let valid = FPQuat::from_axis_angle(FPVec3::Y, fp!(0.75));
        let valid_value = desc.read(bytemuck::bytes_of(&valid));
        let original = bytemuck::bytes_of(&valid).to_vec();
        let mut bytes = original.clone();
        desc.write(&mut bytes, &valid_value).unwrap();
        assert_eq!(bytes, original);

        for invalid in [
            FPQuat::new(FP::ZERO, FP::ZERO, FP::ZERO, FP::ZERO),
            FPQuat::new(FP::ZERO, FP::ZERO, FP::ZERO, fp!(0.5)),
            FPQuat::new(FP::ZERO, FP::ZERO, FP::ZERO, fp!(1.01)),
        ] {
            let value = desc.read(bytemuck::bytes_of(&invalid));
            let before = bytes.clone();
            assert!(desc.write(&mut bytes, &value).is_err());
            assert_eq!(
                bytes, before,
                "rejected rotation must leave component bytes untouched"
            );
        }
    }

    #[test]
    fn shape_descriptors_round_trip_canonical_shapes_and_reject_bad_geometry() {
        let desc = Shape::describe();
        for shape in [
            Shape::sphere(fp!(0.5)),
            Shape::capsule(fp!(0.75), fp!(0.25)),
            Shape::cuboid(fp!(0.5), fp!(1), fp!(1.5)),
        ] {
            let original = bytemuck::bytes_of(&shape).to_vec();
            let value = desc.read(&original);
            let mut written = vec![0; size_of::<Shape>()];
            desc.write(&mut written, &value).unwrap();
            assert_eq!(written, original);
        }

        let mut bytes = vec![0; size_of::<Shape>()];
        let bad_box = Value::Variant(
            "box".into(),
            vec![(
                "half_extents".into(),
                vec3(FPVec3::new(FP::ZERO, FP::ONE, FP::ONE)),
            )],
        );
        assert!(desc.write(&mut bytes, &bad_box).is_err());
        let bad_capsule = Value::Variant(
            "capsule".into(),
            vec![
                ("half_length".into(), fixed(FP::ZERO)),
                ("radius".into(), fixed(fp!(0.5))),
            ],
        );
        assert!(desc.write(&mut bytes, &bad_capsule).is_err());
    }

    #[test]
    fn a_hinge_saved_to_a_scene_and_loaded_back_moves_the_same() {
        let mut builder = ComponentRegistryBuilder::new();
        crate::register(&mut builder);
        crate::register_joints(&mut builder);
        let frame_registry = builder.build();
        let mut types = TypeRegistry::new();
        register_reflect(&mut types);
        register_joints_reflect(&mut types);

        let mut original = Frame::new(frame_registry.clone());
        crate::init(&mut original, PhysicsConfig::default());
        let pivot = crate::spawn_body(&mut original, Body::new_static(FPVec3::new(FP::ZERO, fp!(10), FP::ZERO)), Collider::new(Shape::sphere(fp!(0.1))));
        let shape = Shape::sphere(fp!(0.2));
        let ball = crate::spawn_body(&mut original, Body::new_dynamic(FPVec3::new(fp!(3), fp!(10), FP::ZERO), &shape, FP::ONE), Collider::new(shape));
        let z = FPVec3::new(FP::ZERO, FP::ZERO, FP::ONE);
        crate::add_joint(&mut original, Joint::hinge(pivot, ball, FPVec3::ZERO, FPVec3::new(fp!(-3), FP::ZERO, FP::ZERO), z).with_limits(fp!(-0.5), fp!(0.5)));

        let yaml = Scene::unbake(&types, &original, None).unwrap().to_yaml();
        assert!(yaml.contains("orr_physics3d::Joint") && yaml.contains("kind: hinge"), "the joint is in the scene:
{yaml}");
        assert!(!yaml.contains("ref_a") && !yaml.contains("axis_b"), "recorded axes stay out of the file");
        let mut loaded = Frame::new(frame_registry);
        Scene::parse(&yaml, &types).unwrap().bake(&types, &mut loaded).unwrap();

        let mut sc = (crate::Scratch::new(), crate::Scratch::new());
        for tick in 1..=60 {
            original.set_tick(tick);
            loaded.set_tick(tick);
            crate::step(&mut original, &mut sc.0);
            crate::step(&mut loaded, &mut sc.1);
        }
        assert_eq!(original.dense::<Body>().1, loaded.dense::<Body>().1, "the loaded door swings like the original");
        assert_eq!(original.dense::<Joint>().1, loaded.dense::<Joint>().1, "and records the same axes");
    }

    #[test]
    fn a_prismatic_joint_saved_to_a_scene_and_loaded_back_slides_the_same() {
        let mut builder = ComponentRegistryBuilder::new();
        crate::register(&mut builder);
        crate::register_joints(&mut builder);
        let frame_registry = builder.build();
        let mut types = TypeRegistry::new();
        register_reflect(&mut types);
        register_joints_reflect(&mut types);

        let mut original = Frame::new(frame_registry.clone());
        crate::init(&mut original, PhysicsConfig::default());
        let rail = crate::spawn_body(&mut original, Body::new_static(FPVec3::new(FP::ZERO, fp!(10), FP::ZERO)), Collider::new(Shape::sphere(fp!(0.1))));
        let shape = Shape::sphere(fp!(0.2));
        let slider = crate::spawn_body(&mut original, Body::new_dynamic(FPVec3::new(fp!(0.5), fp!(10), FP::ZERO), &shape, FP::ONE), Collider::new(shape));
        let axis = FPVec3::new(FP::ONE, FP::ONE, FP::ZERO);
        crate::add_joint(&mut original, Joint::prismatic(rail, slider, FPVec3::ZERO, FPVec3::ZERO, axis).with_motor(fp!(1), fp!(20)).with_limits(fp!(-1), fp!(2)));

        let yaml = Scene::unbake(&types, &original, None).unwrap().to_yaml();
        assert!(yaml.contains("kind: prismatic"), "the joint is in the scene:
{yaml}");
        assert!(!yaml.contains("ref_a") && !yaml.contains("axis_b"), "recorded terms stay out of the file");
        let mut loaded = Frame::new(frame_registry);
        Scene::parse(&yaml, &types).unwrap().bake(&types, &mut loaded).unwrap();

        let mut sc = (crate::Scratch::new(), crate::Scratch::new());
        for tick in 1..=60 {
            original.set_tick(tick);
            loaded.set_tick(tick);
            crate::step(&mut original, &mut sc.0);
            crate::step(&mut loaded, &mut sc.1);
        }
        assert_eq!(original.dense::<Body>().1, loaded.dense::<Body>().1, "the loaded slider moves like the original");
        assert_eq!(original.dense::<Joint>().1, loaded.dense::<Joint>().1, "and records the same terms");
    }

    #[test]
    fn a_spring_joint_saved_to_a_scene_and_loaded_back_swings_the_same() {
        let mut builder = ComponentRegistryBuilder::new();
        crate::register(&mut builder);
        crate::register_joints(&mut builder);
        let frame_registry = builder.build();
        let mut types = TypeRegistry::new();
        register_reflect(&mut types);
        register_joints_reflect(&mut types);

        let mut original = Frame::new(frame_registry.clone());
        crate::init(&mut original, PhysicsConfig::default());
        let hook = crate::spawn_body(&mut original, Body::new_static(FPVec3::new(FP::ZERO, fp!(10), FP::ZERO)), Collider::new(Shape::sphere(fp!(0.1))));
        let shape = Shape::sphere(fp!(0.2));
        let bob = crate::spawn_body(&mut original, Body::new_dynamic(FPVec3::new(FP::ZERO, fp!(7), FP::ZERO), &shape, FP::ONE), Collider::new(shape));
        crate::add_joint(&mut original, Joint::spring(hook, bob, FPVec3::ZERO, FPVec3::ZERO, fp!(2), fp!(1.5), fp!(0.25)));

        let yaml = Scene::unbake(&types, &original, None).unwrap().to_yaml();
        assert!(yaml.contains("kind: spring"), "the joint is in the scene:
{yaml}");
        let mut loaded = Frame::new(frame_registry);
        Scene::parse(&yaml, &types).unwrap().bake(&types, &mut loaded).unwrap();
        assert_eq!(original.dense::<Joint>().1, loaded.dense::<Joint>().1, "the spring terms survive the file");

        let mut sc = (crate::Scratch::new(), crate::Scratch::new());
        for tick in 1..=60 {
            original.set_tick(tick);
            loaded.set_tick(tick);
            crate::step(&mut original, &mut sc.0);
            crate::step(&mut loaded, &mut sc.1);
        }
        assert_eq!(original.dense::<Body>().1, loaded.dense::<Body>().1, "the loaded spring moves like the original");
    }

    #[test]
    fn physics_state_init_allocates_a_fresh_cache_and_preserves_authored_config() {
        let mut builder = ComponentRegistryBuilder::new();
        crate::register(&mut builder);
        let frame_registry = builder.build();

        let mut types = TypeRegistry::new();
        register_reflect(&mut types);
        let hook = types
            .get("orr_physics3d::PhysicsState")
            .unwrap()
            .init_hook()
            .unwrap();

        let mut fresh = Frame::new(frame_registry.clone());
        hook(&mut fresh, false);
        let fresh_state = *fresh.singleton::<PhysicsState>();
        assert_eq!(fresh_state.config, PhysicsConfig::default());
        assert_ne!(fresh_state.contacts, FrameList::<ContactCache>::NONE);
        assert!(fresh.list(fresh_state.contacts).is_empty());

        let authored = PhysicsConfig {
            gravity: FPVec3::new(fp!(1), fp!(-4), fp!(2)),
            substeps: 6,
            ..PhysicsConfig::default()
        };
        let mut baked = Frame::new(frame_registry);
        baked.set_singleton(PhysicsState {
            config: authored,
            contacts: FrameList::<ContactCache>::NONE,
        });
        hook(&mut baked, true);
        let baked_state = *baked.singleton::<PhysicsState>();
        assert_eq!(baked_state.config, authored);
        assert_ne!(baked_state.contacts, FrameList::<ContactCache>::NONE);
        assert!(baked.list(baked_state.contacts).is_empty());
    }

    #[test]
    fn scene_parse_rejects_capsule_overall_extent_without_mutating_target() {
        assert_invalid_scene_load_preserves_target(
            |scene| {
                let (_, shape) = collider_fields_mut(scene)
                    .iter_mut()
                    .find(|(name, _)| name == "shape")
                    .unwrap();
                *shape = Value::Variant(
                    "capsule".into(),
                    vec![
                        ("half_length".into(), fixed(fp!(600))),
                        ("radius".into(), fixed(fp!(500))),
                    ],
                );
            },
            "half_length: half_length + radius must be at most 1000",
        );
    }

    #[test]
    fn scene_parse_rejects_non_unit_quaternion_without_mutating_target() {
        assert_invalid_scene_load_preserves_target(
            |scene| {
                let (_, rot) = body_fields_mut(scene)
                    .iter_mut()
                    .find(|(name, _)| name == "rot")
                    .unwrap();
                *rot = Value::Variant(
                    "unit".into(),
                    vec![
                        ("x".into(), fixed(FP::ONE)),
                        ("y".into(), fixed(FP::ONE)),
                        ("z".into(), fixed(FP::ZERO)),
                        ("w".into(), fixed(FP::ZERO)),
                    ],
                );
            },
            "quaternion must have unit length (squared length within 0.001 of 1)",
        );
    }
}
