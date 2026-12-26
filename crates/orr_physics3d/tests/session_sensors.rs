//! Sensor events through `orr_session`: with rollbacks, the view gets every
//! enter and exit verified once, equal on both peers and to a plain run.
#![deny(clippy::float_arithmetic)]

use std::collections::BTreeMap;

use bytemuck::{Pod, Zeroable};
use orr_ecs::{ComponentRegistryBuilder, Frame};
use orr_fp::{fp, FPVec3, FrameRng, FP};
use orr_physics3d::{init, register, register_sensors, spawn_body, Body, Collider, PhysicsConfig, PhysicsSystem, Shape, TriggerEvent};
use orr_session::{compare_checksums, AdvanceResult, EventStatus, LoopbackNetwork, Session, SessionConfig};
use orr_sim::{decode_pod, encode_pod, EventKey, Game, PlayerSlot, SimCommand, SimContext, Simulation, System, TickInputs};

const SEED: u64 = 9;
const WALKERS: u32 = 2;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Pod, Zeroable)]
struct Walk {
    x: i32,
    z: i32,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Pod, Zeroable)]
struct NoCommand {
    _pad: u32,
}

impl SimCommand for NoCommand {
    fn encode(&self, out: &mut Vec<u8>) {
        encode_pod(self, out)
    }
    fn decode(bytes: &[u8]) -> Option<Self> {
        decode_pod(bytes)
    }
}

/// The player whose walker this is.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
struct Walker {
    slot: u32,
}

struct Zones;

struct WalkSystem;

impl System<Zones> for WalkSystem {
    fn name(&self) -> &'static str {
        "WalkSystem"
    }

    fn run(&mut self, ctx: &mut SimContext<Zones>) {
        for (_, (walker, body)) in ctx.frame.query::<(&Walker, &mut Body)>() {
            let walk = *ctx.inputs.input(PlayerSlot(walker.slot as u8));
            body.vel = FPVec3::new(fp!(6) * walk.x.clamp(-1, 1), FP::ZERO, fp!(6) * walk.z.clamp(-1, 1));
        }
    }
}

impl Game for Zones {
    type Input = Walk;
    type Command = NoCommand;
    type Event = TriggerEvent;
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        register(builder);
        register_sensors(builder);
        builder.register_component::<Walker>("Walker");
    }

    fn setup(frame: &mut Frame, _: &()) {
        init(frame, PhysicsConfig::default());
        for i in 0..9 {
            let pos = FPVec3::new(FP::from_int(i % 3 - 1) * 2, FP::ZERO, FP::from_int(i / 3 - 1) * 2);
            spawn_body(frame, Body::new_static(pos), Collider::new(Shape::sphere(fp!(0.6))).with_filter(1, 2).sensor());
        }
        for slot in 0..WALKERS {
            let body = Body::new_kinematic(FPVec3::new(FP::from_int(slot as i32), FP::ZERO, FP::ONE));
            let walker = spawn_body(frame, body, Collider::new(Shape::capsule(fp!(0.5), fp!(0.3))).with_filter(2, !0));
            frame.add(walker, Walker { slot });
        }
    }

    fn systems() -> Vec<Box<dyn System<Self>>> {
        vec![Box::new(WalkSystem), Box::new(PhysicsSystem::<Zones>::new().with_triggers(|event| event))]
    }
}

/// Walks one way for 12 ticks and back for 12, so nobody leaves the zones.
fn bot(tick: u64, slot: u8) -> Walk {
    let mut rng = FrameRng::new(((tick / 24) << 8) ^ u64::from(slot));
    let way = if tick / 12 % 2 == 0 { 1 } else { -1 };
    Walk { x: rng.range_i32(-1, 2) * way, z: rng.range_i32(-1, 2) * way }
}

#[test]
fn both_peers_verify_the_events_of_a_plain_simulation() {
    const TICKS: u64 = 500;
    let (end_a, end_b, clock) = LoopbackNetwork::new::<Zones>(4, 1, 777);
    let config = |slot| SessionConfig::new(2, PlayerSlot(slot), SEED, 60);
    let delay = u64::from(config(0).input_delay);
    let mut peers = [Session::<Zones, _>::new((), config(0), end_a), Session::<Zones, _>::new((), config(1), end_b)];

    let mut scripted: BTreeMap<u64, [Walk; 2]> = BTreeMap::new();
    let mut verified: [Vec<(EventKey, TriggerEvent)>; 2] = Default::default();
    let (mut rollbacks, mut canceled) = (0, 0);
    for call in 1..=TICKS {
        let target = call + delay;
        let walks = [bot(target, 0), bot(target, 1)];
        scripted.insert(target, walks);
        clock.tick();
        for (i, peer) in peers.iter_mut().enumerate() {
            if let AdvanceResult::Advanced { rollback, events, .. } = peer.advance(walks[i], Vec::new()) {
                rollbacks += u32::from(rollback.is_some());
                for (key, status) in events.into_vec() {
                    match status {
                        EventStatus::Verified(event) => verified[i].push((key, event)),
                        EventStatus::Canceled => canceled += 1,
                        EventStatus::Predicted(_) => {}
                    }
                }
            }
        }
    }
    assert!(rollbacks > 0 && canceled > 0, "{rollbacks} rollbacks, {canceled} canceled events");
    assert!(compare_checksums(peers[0].checksums(), peers[1].checksums()).is_empty());

    let mut sim = Simulation::<Zones>::new((), 60, SEED);
    let mut plain = Vec::new();
    for tick in 1..=TICKS {
        let mut inputs = TickInputs::<Walk, NoCommand>::new(tick, 2);
        for (slot, walk) in scripted.get(&tick).copied().unwrap_or_default().into_iter().enumerate() {
            inputs.set_input(PlayerSlot(slot as u8), walk);
        }
        plain.extend(sim.step(&inputs).into_iter().map(|event| (event.key, event.payload)));
    }
    for events in &verified {
        assert!(events.len() > 40, "only {} events", events.len());
        assert_eq!(events[..], plain[..events.len()]);
    }
}
