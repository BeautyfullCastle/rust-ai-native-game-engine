//! The rules of the 3D template of `orr new`, run on its level without a window.
// Test harness: the clippy rules of sim code do not apply.
#![allow(clippy::disallowed_types)]
// The view half of the template uses floats.
#![allow(clippy::float_arithmetic)]

/// The `src/main.rs` of a new 3D project.
#[path = "../templates/new_game_3d/main.rs"]
#[allow(dead_code)]
mod game;

use game::{Move, Picked, Roll, Score};
use orr_app::{Action, InputContext, Overlay, PadAxis, PadEvent, Screen};
use orr_physics3d::{Body, Collider};
use orr_reflect::{Scene, TypeRegistry};
use orr_sim::{fp, FPVec3, PlayerSlot, Simulation, TickInputs, FP};

const PLAYER_LAYER: u32 = 2;
const GEM_LAYER: u32 = 4;

fn level() -> (Scene, TypeRegistry) {
    let mut types = TypeRegistry::new();
    orr_physics3d::register_reflect(&mut types);
    orr_gfx::register_reflect(&mut types);
    assert!(types.check_against(&Simulation::<Roll>::build_registry()).is_empty());
    let scene = Scene::parse(include_str!("../templates/new_game_3d/level.scene.yaml"), &types).expect("the level parses");
    (scene, types)
}

fn start() -> Simulation<Roll> {
    let (scene, types) = level();
    Simulation::<Roll>::with_setup(60, 42, 0, |frame| {
        scene.bake(&types, frame).expect("the level bakes");
    })
}

/// Steps once and returns the events for the window.
fn tick(sim: &mut Simulation<Roll>, input: Move) -> Vec<Picked> {
    let mut inputs = TickInputs::<Move, ()>::new(sim.tick() + 1, 1);
    inputs.set_input(PlayerSlot(0), input);
    sim.step(&inputs).into_iter().map(|event| event.payload).collect()
}

/// Positions of the bodies on a collision layer.
fn at(sim: &Simulation<Roll>, layer: u32) -> Vec<FPVec3> {
    let frame = sim.frame();
    let bodies = frame.dense::<Body>().0.iter();
    bodies.filter(|&&e| frame.get::<Collider>(e).is_some_and(|c| c.layer == layer)).map(|&e| frame.get::<Body>(e).unwrap().pos).collect()
}

/// The keys that head for `(x, z)`.
fn toward(from: FPVec3, x: FP, z: FP) -> Move {
    let key = |d: FP| i32::from(d > fp!(0.2)) - i32::from(d < fp!(-0.2));
    Move { dx: key(x - from.x), dz: key(z - from.z) }
}

#[test]
fn the_level_has_a_player_a_light_crates_and_five_gems() {
    let (scene, _) = level();
    let names: Vec<&str> = scene.entities.values().filter_map(|e| e.name.as_deref()).collect();
    for name in ["player", "floor", "wall_north", "wall_south", "wall_west", "wall_east", "crate_1", "gem_1", "sun"] {
        assert!(names.contains(&name), "no {name} in {names:?}");
    }
    let sim = start();
    assert_eq!((at(&sim, PLAYER_LAYER).len(), at(&sim, GEM_LAYER).len()), (1, 5));
    assert_eq!(sim.frame().singleton::<Score>().gems, 0);
}

#[test]
fn the_same_keys_give_the_same_checksum_and_other_keys_another() {
    let run = |first: Move| {
        let mut sim = start();
        for t in 0..180 {
            tick(&mut sim, if t < 90 { first } else { Move { dx: 0, dz: -1 } });
        }
        sim.checksum()
    };
    let right = Move { dx: 1, dz: 0 };
    assert_eq!(run(right), run(right));
    assert_ne!(run(right), run(Move { dx: -1, dz: 0 }));
}

#[test]
fn the_keys_roll_the_ball_and_the_walls_keep_it_inside() {
    let mut sim = start();
    let before = at(&sim, PLAYER_LAYER)[0];
    for _ in 0..600 {
        tick(&mut sim, Move { dx: 9, dz: 0 }); // out of range input counts as 1
    }
    let after = at(&sim, PLAYER_LAYER)[0];
    assert!(after.x > before.x + fp!(3), "{after:?}");
    assert!(after.x < fp!(10) && after.y > fp!(0), "{after:?}");
}

#[test]
fn touching_a_gem_collects_it_and_tells_the_window_once() {
    let mut sim = start();
    let mut heard = Vec::new();
    for _ in 0..240 {
        if sim.frame().singleton::<Score>().gems > 0 {
            break;
        }
        let ball = at(&sim, PLAYER_LAYER)[0];
        heard.extend(tick(&mut sim, toward(ball, fp!(-3.5), fp!(3)))); // gem_1
    }
    for _ in 0..30 {
        heard.extend(tick(&mut sim, Move::default()));
    }
    assert_eq!(heard, [Picked { gems: 1 }]);
    assert_eq!(sim.frame().singleton::<Score>().gems, 1);
    assert_eq!(at(&sim, GEM_LAYER).len(), 4);
}

#[test]
fn the_ball_pushes_a_crate() {
    let mut sim = start();
    let crates = at(&sim, 1);
    for _ in 0..120 {
        tick(&mut sim, Move { dx: 0, dz: -1 });
    }
    let moved = at(&sim, 1).iter().zip(&crates).filter(|(now, was)| (**now - **was).length_sq() > fp!(1)).count();
    assert!(moved > 0, "no crate moved");
}

#[test]
fn a_stick_pushed_up_rolls_away_from_the_camera() {
    let mut keys = InputContext::default();
    assert_eq!(game::read_input(&keys), Move::default());
    keys.apply_pad(PadEvent::Axis { pad: 0, axis: PadAxis::LeftY, value: 1.0 });
    assert_eq!(game::read_input(&keys), Move { dx: 0, dz: -1 });
}

#[test]
fn the_pause_screen_opens_the_keys_of_the_game() {
    let screens = game::screens();
    assert!(!screens.act(Action::Keys), "not while the game runs");
    assert!(screens.pause() && screens.act(Action::Keys));
    assert_eq!(screens.screen(), Screen::Keys);
    let mut overlay = Overlay::default();
    overlay.set_screen_size([1280.0, 720.0]);
    screens.draw(&mut overlay);
    let words: Vec<&str> = overlay.texts().iter().flat_map(|item| item.text.split_whitespace()).collect();
    let rows: Vec<&str> = "FORWARD W BACK S LEFT A RIGHT D PAUSE P".split(' ').collect();
    assert!(words.windows(rows.len()).any(|part| part == rows), "{words:?}");
}
