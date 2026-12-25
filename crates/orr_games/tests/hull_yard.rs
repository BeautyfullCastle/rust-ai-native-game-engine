//! Golden checksum of the `HullYard` sample: the same value on every target.

use orr_games::hull_yard_game::{build_id, HullYard, NoCommand, DROPS, TICK_RATE};
use orr_physics3d::{Body, BODY_DYNAMIC};
use orr_sim::{Simulation, TickInputs};

#[test]
fn golden_hull_yard() {
    let mut sim = Simulation::<HullYard>::with_build_id((), TICK_RATE, 777, build_id());
    for t in 1..=300 {
        sim.step(&TickInputs::<u32, NoCommand>::new(t, 1));
    }
    let (_, bodies) = sim.frame().dense::<Body>();
    let dynamic: Vec<_> = bodies.iter().filter(|b| b.kind == BODY_DYNAMIC).collect();
    assert_eq!(dynamic.len() as u32, DROPS);
    // Nothing fell through the floor.
    assert!(dynamic.iter().all(|b| b.pos.y > orr_fp::FP::ZERO), "{dynamic:?}");
    assert_eq!(sim.checksum(), 0xf088_4891_315c_cfe4);
}
