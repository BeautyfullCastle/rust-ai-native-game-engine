//! The rules of the 2D template of `orr new`, run on its level without a window.
// Test harness: the clippy rules of sim code do not apply.
#![allow(clippy::disallowed_types)]
// The view half of the template uses floats.
#![allow(clippy::float_arithmetic)]

/// The `src/main.rs` of a new 2D project.
#[path = "../templates/new_game/main.rs"]
#[allow(dead_code)]
mod game;

use game::{Coin, Collect, Move, Picked, Pos, Score};
use orr_app::{InputContext, PadAxis, PadEvent};
use orr_reflect::{Scene, TypeRegistry};
use orr_sim::{fp, PlayerSlot, Simulation, TickInputs};

fn start() -> Simulation<Collect> {
    let mut types = TypeRegistry::new();
    types.register_component::<Pos>("Pos");
    types.register_component::<Score>("Score");
    types.register_component::<Coin>("Coin");
    let scene = Scene::parse(include_str!("../templates/new_game/level.scene.yaml"), &types).expect("the level parses");
    Simulation::with_setup(60, 42, 0, |frame| {
        scene.bake(&types, frame).expect("the level bakes");
    })
}

/// Steps once and returns the events for the window.
fn tick(sim: &mut Simulation<Collect>, input: Move) -> Vec<Picked> {
    let mut inputs = TickInputs::<Move, ()>::new(sim.tick() + 1, 1);
    inputs.set_input(PlayerSlot(0), input);
    sim.step(&inputs).into_iter().map(|event| event.payload).collect()
}

fn points(sim: &Simulation<Collect>) -> u32 {
    sim.frame().dense::<Score>().1.iter().map(|score| score.points).sum()
}

#[test]
fn every_point_of_the_score_comes_with_one_event() {
    let mut sim = start();
    // Off to the first coin of the level, at (-2.5, 1.5).
    let mut heard = Vec::new();
    for t in 0..25 {
        heard.extend(tick(&mut sim, Move { dx: -1, dy: i32::from(t < 15) }));
    }
    assert!(!heard.is_empty(), "the coin of the level was not collected");
    // Then back and forth among the coins that appear.
    for t in 0..1800_i32 {
        let step = |every: i32| if (t / every) % 2 == 0 { 1 } else { -1 };
        heard.extend(tick(&mut sim, Move { dx: step(90), dy: step(23) }));
        assert_eq!(points(&sim), heard.iter().map(|picked| picked.value).sum::<u32>());
    }
    assert!(heard.len() > 3, "{heard:?}");
}

#[test]
fn the_same_keys_give_the_same_checksum() {
    let run = |dx: i32| {
        let mut sim = start();
        for _ in 0..180 {
            tick(&mut sim, Move { dx, dy: 1 });
        }
        sim.checksum()
    };
    assert_eq!(run(1), run(1));
    assert_ne!(run(1), run(-1));
}

#[test]
fn the_left_stick_moves_the_player_like_the_keys() {
    let mut keys = InputContext::default();
    assert_eq!(game::read_input(&keys), Move::default());
    keys.apply_pad(PadEvent::Axis { pad: 0, axis: PadAxis::LeftX, value: -1.0 });
    keys.apply_pad(PadEvent::Axis { pad: 0, axis: PadAxis::LeftY, value: 1.0 });
    assert_eq!(game::read_input(&keys), Move { dx: -1, dy: 1 });
    let mut sim = start();
    tick(&mut sim, game::read_input(&keys));
    assert!(sim.frame().dense::<Pos>().1.iter().any(|pos| pos.x == fp!(-0.1) && pos.y == fp!(0.1)));
}
