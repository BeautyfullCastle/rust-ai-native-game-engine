//! `HullYard`: convex hull colliders falling on a floor, together with a box,
//! a sphere and a capsule, through a sensor zone in the middle that reports who
//! is inside. A small sample of `orr_physics3d` hulls and sensors; it takes no input.
//!
//! This is sim code: no floats, no wall clock, no hash maps.
#![deny(clippy::float_arithmetic)]
#![deny(clippy::disallowed_types)]

use std::sync::{Arc, LazyLock};

use bytemuck::{Pod, Zeroable};
use orr_ecs::{ComponentRegistryBuilder, Entity, Frame};
use orr_fp::{fp, FPQuat, FPVec3, FrameRng, FP};
use orr_physics3d::{
    init, overlaps, register, register_sensors, spawn_body, Body, Collider, Hull, HullCatalog, HullSet, PhysicsConfig,
    PhysicsSystem, Shape, TriggerEvent, BODY_DYNAMIC, TRIGGER_ENTER,
};
use orr_reflect::TypeRegistry;
use orr_sim::{Game, System};

pub use crate::yard3d_game::NoCommand;

/// A sensor overlap of the zone (or of an authored sensor) started or ended.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct ZoneEvent {
    /// Lower-indexed entity of the pair.
    pub a: Entity,
    /// Higher-indexed entity of the pair.
    pub b: Entity,
    /// 1 on enter, 0 on exit.
    pub entered: u32,
    /// Explicit padding.
    pub _pad: u32,
}

fn zone_event(t: TriggerEvent) -> ZoneEvent {
    ZoneEvent { a: t.a, b: t.b, entered: u32::from(t.kind == TRIGGER_ENTER), _pad: 0 }
}

/// Dynamic bodies overlapping the sensor `zone` in the last step.
pub fn bodies_inside(frame: &Frame, zone: Entity) -> u32 {
    let dynamic = |e: Entity| frame.get::<Body>(e).is_some_and(|b| b.kind == BODY_DYNAMIC);
    overlaps(frame).iter().filter(|p| (p.a == zone && dynamic(p.b)) || (p.b == zone && dynamic(p.a))).count() as u32
}

/// Fixed sim rate of the sample.
pub const TICK_RATE: u32 = 60;
/// Hull indices in [`hulls`].
pub const WEDGE: u32 = 0;
pub const ROCK: u32 = 1;
pub const CRATE: u32 = 2;
/// Bodies dropped by `setup`, cycling through wedge, rock, crate, box, sphere and capsule.
pub const DROPS: u32 = 30;

/// Folded with the hull hash into the build id.
const CODE_ID: u64 = 0x4855_4C4C_5941_5245;
const LAYOUT_SEED: u64 = 0x5EED_0481;

static HULLS: LazyLock<Arc<HullSet>> = LazyLock::new(|| Arc::new(HullSet::new(vec![wedge(), rock(), crate_hull()])));

/// The hulls of the scene. `Game::systems` takes no configuration, so they live in a static.
pub fn hulls() -> &'static Arc<HullSet> {
    &HULLS
}

struct Names;

impl HullCatalog for Names {
    const NAMES: &'static [&'static str] = &["wedge", "rock", "crate"];

    fn hulls() -> &'static HullSet {
        &HULLS
    }
}

/// Registers the types of a `HullYard` scene file. Its colliders can name a hull and be sensors.
pub fn register_reflect(types: &mut TypeRegistry) {
    orr_physics3d::register_reflect_with_hulls::<Names>(types);
    orr_physics3d::register_sensors_reflect(types);
}

/// The value for `SessionConfig::build_id`: peers with other hulls are refused at join.
pub fn build_id() -> u64 {
    orr_sim::frame_build_id(CODE_ID ^ HULLS.content_hash())
}

fn v3(x: FP, y: FP, z: FP) -> FPVec3 {
    FPVec3::new(x, y, z)
}

fn hull_of(points: &[FPVec3]) -> Hull {
    Hull::from_points(points).expect("the sample points make a hull")
}

fn wedge() -> Hull {
    let (x, y, z) = (fp!(1), fp!(1.1), fp!(0.8));
    hull_of(&[
        v3(-x, FP::ZERO, -z),
        v3(x, FP::ZERO, -z),
        v3(-x, FP::ZERO, z),
        v3(x, FP::ZERO, z),
        v3(-x, y, -z),
        v3(-x, y, z),
    ])
}

fn rock() -> Hull {
    hull_of(&[
        v3(fp!(1.0), fp!(0), fp!(0.1)),
        v3(fp!(-0.9), fp!(0.1), fp!(0.2)),
        v3(fp!(0.1), fp!(0.8), fp!(0)),
        v3(fp!(0), fp!(-0.7), fp!(0.1)),
        v3(fp!(0.2), fp!(0.1), fp!(0.9)),
        v3(fp!(-0.1), fp!(0), fp!(-0.8)),
        v3(fp!(0.6), fp!(0.5), fp!(0.5)),
        v3(fp!(-0.6), fp!(0.5), fp!(-0.4)),
        v3(fp!(0.5), fp!(-0.4), fp!(-0.5)),
        v3(fp!(-0.5), fp!(-0.45), fp!(0.45)),
    ])
}

fn crate_hull() -> Hull {
    let h = fp!(0.6);
    hull_of(&core::array::from_fn::<_, 8, _>(|i| {
        let side = |bit: usize| if i >> bit & 1 == 1 { h } else { -h };
        v3(side(0), side(1), side(2))
    }))
}

/// Drop `i` at `pos`: the three hulls, then a box, a sphere and a capsule.
fn drop_body(i: u32, pos: FPVec3) -> (Body, Collider) {
    let kind = i % 6;
    let shape = match kind {
        3 => Shape::cuboid(fp!(0.6), fp!(0.45), fp!(0.6)),
        4 => Shape::sphere(fp!(0.6)),
        5 => Shape::capsule(fp!(0.55), fp!(0.35)),
        hull => HULLS.shape(hull).expect("hull in the set"),
    };
    let body = match kind {
        3..=5 => Body::new_dynamic(pos, &shape, FP::ONE),
        hull => HULLS.body(pos, hull, FP::ONE).expect("hull in the set"),
    };
    (body, Collider::new(shape).with_friction(fp!(0.6)).with_restitution(fp!(0.1)))
}

pub struct HullYard;

impl Game for HullYard {
    type Input = u32;
    type Command = NoCommand;
    type Event = ZoneEvent;
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        register(builder);
        register_sensors(builder);
    }

    fn setup(frame: &mut Frame, (): &()) {
        init(frame, PhysicsConfig::default());
        let floor = Shape::cuboid(fp!(12), fp!(1), fp!(12));
        spawn_body(frame, Body::new_static(v3(FP::ZERO, -FP::ONE, FP::ZERO)), Collider::new(floor).with_friction(fp!(0.7)));
        // Low walls keep rolling bodies on the floor.
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let half = if x != 0 { v3(fp!(0.25), fp!(0.4), fp!(7.5)) } else { v3(fp!(7.5), fp!(0.4), fp!(0.25)) };
            let pos = v3(FP::from_int(x) * fp!(7.25), fp!(0.4), FP::from_int(z) * fp!(7.25));
            spawn_body(frame, Body::new_static(pos), Collider::new(Shape::cuboid(half.x, half.y, half.z)));
        }
        let mut rng = FrameRng::new(LAYOUT_SEED);
        for i in 0..DROPS {
            // Layers of a 4 x 3 grid above the floor.
            let (column, row, layer) = (i % 4, i / 4 % 3, i / 12);
            let pos = v3(
                (FP::from_int(column as i32) - fp!(1.5)) * fp!(2.4) + rng.range_fp(-fp!(0.3), fp!(0.3)),
                fp!(1.6) + FP::from_int(layer as i32) * fp!(2.6),
                (FP::from_int(row as i32) - FP::ONE) * fp!(2.4) + rng.range_fp(-fp!(0.3), fp!(0.3)),
            );
            let turn = FPQuat::from_axis_angle(FPVec3::Y, rng.range_fp(-fp!(3), fp!(3)))
                .hamilton_mul(FPQuat::from_axis_angle(FPVec3::X, rng.range_fp(-fp!(0.8), fp!(0.8))));
            let (body, collider) = drop_body(i, pos);
            spawn_body(frame, body.with_rotation(turn), collider);
        }
        // Spawned last so the other entities keep their indices. It starts above the floor,
        // which is static and would otherwise count as an overlap.
        let zone = Collider::new(Shape::cuboid(fp!(3), fp!(1), fp!(3))).sensor();
        spawn_body(frame, Body::new_static(v3(FP::ZERO, fp!(1.05), FP::ZERO)), zone);
    }

    fn systems() -> Vec<Box<dyn System<Self>>> {
        vec![Box::new(PhysicsSystem::<Self>::with_hulls(HULLS.clone()).with_triggers(zone_event))]
    }
}
