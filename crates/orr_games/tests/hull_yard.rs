//! Golden checksum of the `HullYard` sample: the same value on every target.

use orr_games::hull_yard_game::{bodies_inside, build_id, HullYard, NoCommand, ZoneEvent, DROPS, TICK_RATE};
use orr_physics3d::{Body, Collider, BODY_DYNAMIC};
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
    assert_eq!(sim.checksum(), 0xff5a_6db7_2850_a142);
}

#[test]
fn the_zone_counts_its_bodies_and_rolls_back_with_the_frame() {
    let mut sim = Simulation::<HullYard>::with_build_id((), TICK_RATE, 777, build_id());
    let (entities, colliders) = sim.frame().dense::<Collider>();
    let zone = entities[colliders.iter().position(Collider::is_sensor).expect("a zone")];
    let step = |sim: &mut Simulation<HullYard>| {
        let tick = sim.tick() + 1;
        let events: Vec<ZoneEvent> = sim.step(&TickInputs::<u32, NoCommand>::new(tick, 1)).iter().map(|e| e.payload).collect();
        (events, bodies_inside(sim.frame(), zone), sim.checksum())
    };
    let mut inside = 0;
    for _ in 0..120 {
        let (events, count, _) = step(&mut sim);
        inside += events.iter().map(|e| if e.entered == 1 { 1 } else { -1 }).sum::<i64>();
        assert_eq!(i64::from(count), inside, "the events add up to the count");
    }
    assert!(inside > 0, "bodies end up in the zone");

    let snapshot = sim.frame().clone();
    let predicted: Vec<_> = (0..30).map(|_| step(&mut sim)).collect();
    sim.restore(&snapshot);
    let replayed: Vec<_> = (0..30).map(|_| step(&mut sim)).collect();
    assert_eq!(replayed, predicted);
}
