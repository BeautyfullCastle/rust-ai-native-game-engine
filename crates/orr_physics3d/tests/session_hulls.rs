//! A hull game through `orr_session`: two peers with rollbacks agree with each
//! other and with a plain simulation, and the hull content hash reaches the
//! build hash that a join compares.
#![deny(clippy::float_arithmetic)]
mod common;

use std::sync::{Arc, LazyLock};

use bytemuck::{Pod, Zeroable};
use common::hulls::*;
use orr_ecs::{ComponentRegistryBuilder, Frame};
use orr_fp::{fp, FPQuat, FPVec3, FP};
use orr_physics3d::{init, register, set_velocity, spawn_body, Body, Collider, HullSet, PhysicsConfig, PhysicsSystem, Shape};
use orr_session::{
    compare_checksums, require_same_build_hash, AdvanceResult, LoopbackNetwork, Session, SessionConfig,
};
use orr_sim::{decode_pod, encode_pod, Game, PlayerSlot, SimCommand, SimContext, Simulation, System, TickInputs};

static HULLS: LazyLock<Arc<HullSet>> = LazyLock::new(sample_hulls);
const GAME_CODE_ID: u64 = 0x4855_4c4c_0001;

fn build_id(hulls: &HullSet) -> u64 {
    orr_sim::frame_build_id(GAME_CODE_ID ^ hulls.content_hash())
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Pod, Zeroable)]
struct Push {
    x: i32,
    z: i32,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Pod, Zeroable)]
struct Nothing {
    unused: u32,
}

impl SimCommand for Nothing {
    fn encode(&self, out: &mut Vec<u8>) {
        encode_pod(self, out)
    }
    fn decode(bytes: &[u8]) -> Option<Self> {
        decode_pod(bytes)
    }
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
struct Player {
    slot: u32,
}

struct HullGame;

struct PushSystem;

impl System<HullGame> for PushSystem {
    fn name(&self) -> &'static str {
        "PushSystem"
    }

    fn run(&mut self, ctx: &mut SimContext<HullGame>) {
        let players: Vec<_> = ctx.frame.query::<(&Player,)>().map(|(e, (p,))| (e, p.slot)).collect();
        for (entity, slot) in players {
            let push = *ctx.inputs.input(PlayerSlot(slot as u8));
            if push.x != 0 || push.z != 0 {
                let velocity = FPVec3::new(FP::from_int(push.x.clamp(-1, 1) * 4), FP::ZERO, FP::from_int(push.z.clamp(-1, 1) * 4));
                set_velocity(ctx.frame, entity, velocity, FPVec3::ZERO);
            }
        }
    }
}

impl Game for HullGame {
    type Input = Push;
    type Command = Nothing;
    type Event = Nothing;
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        register(builder);
        builder.register_component::<Player>("Player");
    }

    fn setup(frame: &mut Frame, _: &()) {
        init(frame, PhysicsConfig::default());
        let floor = Collider::new(Shape::cuboid(fp!(12), FP::HALF, fp!(12)));
        spawn_body(frame, Body::new_static(FPVec3::new(FP::ZERO, -FP::HALF, FP::ZERO)), floor);
        for i in 0..16 {
            let position = FPVec3::new(FP::from_int(i % 4 * 2 - 3), fp!(1), FP::from_int(i / 4 * 2 - 3));
            let hull = spawn_hull(frame, &HULLS, (i % 4) as u32, position, FPQuat::IDENTITY);
            if i < 2 {
                frame.add(hull, Player { slot: i as u32 });
            }
        }
    }

    fn systems() -> Vec<Box<dyn System<Self>>> {
        vec![Box::new(PushSystem), Box::new(PhysicsSystem::<HullGame>::with_hulls(HULLS.clone()))]
    }
}

fn scripted(tick: u64, slot: u8) -> Push {
    let phase = (tick / 17 + u64::from(slot) * 2) % 4;
    let way = [(1, 0), (0, 1), (-1, 0), (0, -1)][phase as usize];
    Push { x: way.0, z: way.1 }
}

#[test]
fn hull_peers_with_rollbacks_agree_with_a_plain_simulation() {
    let (end_a, end_b, clock) = LoopbackNetwork::new::<HullGame>(4, 1, 99);
    let config = |slot| {
        let mut config = SessionConfig::new(2, PlayerSlot(slot), 3, 60);
        config.build_id = build_id(&HULLS);
        config
    };
    let delay = u64::from(config(0).input_delay);
    let mut a = Session::<HullGame, _>::new((), config(0), end_a);
    let mut b = Session::<HullGame, _>::new((), config(1), end_b);
    let (mut rollbacks, mut first, mut second) = (0, Vec::new(), Vec::new());
    for call in 1..=330u64 {
        clock.tick();
        let results = [a.advance(scripted(call + delay, 0), Vec::new()), b.advance(scripted(call + delay, 1), Vec::new())];
        rollbacks += results.iter().filter(|r| matches!(r, AdvanceResult::Advanced { rollback: Some(_), .. })).count();
        first.extend(a.checksums().iter().skip(first.len()).copied());
        second.extend(b.checksums().iter().skip(second.len()).copied());
    }
    assert!(compare_checksums(&first, &second).is_empty());
    assert!(rollbacks > 0, "latency above the input delay must cause rollbacks");

    let (last_tick, last_checksum) = *first.last().expect("checkpoints");
    let mut plain = Simulation::<HullGame>::with_build_id((), 60, 3, build_id(&HULLS));
    for tick in 1..=last_tick {
        let mut inputs = TickInputs::<Push, Nothing>::new(tick, 2);
        for slot in 0..2 {
            // Ticks before the input delay have the default input.
            if tick > delay {
                inputs.set_input(PlayerSlot(slot), scripted(tick, slot));
            }
        }
        plain.step(&inputs);
    }
    assert_eq!(plain.checksum(), last_checksum);
}

#[test]
fn peers_with_other_hulls_have_another_build_hash() {
    let other = HullSet::new(vec![orr_physics3d::Hull::from_points(&tetrahedron_points()).unwrap()]);
    let hash = |hulls: &HullSet| Simulation::<HullGame>::with_build_id((), 60, 3, build_id(hulls)).build_hash();
    assert!(require_same_build_hash(hash(&HULLS), hash(&sample_hulls())).is_ok());
    assert!(require_same_build_hash(hash(&HULLS), hash(&other)).is_err());
}
