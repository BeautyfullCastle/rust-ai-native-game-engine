//! Tests of the rules: `cargo test --profile iterate`. They play the level without a window.

use orr_app::RulesTest;

use super::*;

const PLAYER: PlayerSlot = PlayerSlot(0);
const RIGHT: Move = Move { dx: 1, dz: 0 };
const AWAY: Move = Move { dx: 0, dz: -1 }; // from the camera

fn start() -> RulesTest<Roll> {
    RulesTest::new(include_str!("../scenes/level.scene.yaml"), scene_types, 1) // one player
}

#[test]
fn the_keys_roll_the_ball_and_the_wall_stops_it() {
    let mut game = start();
    let (ball, wall) = (game.entity("player"), game.entity("wall_east")); // names in the scene file
    let x = |game: &RulesTest<Roll>, entity| game.frame().get::<Body>(entity).unwrap().pos.x;
    let before = x(&game, ball);
    game.hold(PLAYER, RIGHT); // until the next `hold`
    game.run(30); // ticks
    assert!(x(&game, ball) > before);
    game.run(600);
    assert!(x(&game, ball) < x(&game, wall));
}

#[test]
fn a_gem_counts_once() {
    let mut game = start();
    let (ball, gem) = (game.entity("player"), game.entity("gem_1"));
    let at = game.frame().get::<Body>(gem).unwrap().pos;
    // Set up what the test is about: the ball is where the gem is.
    game.edit(|frame| {
        frame.get_mut::<Body>(ball).unwrap().pos = at;
    });
    assert_eq!(game.run(5), [Picked { at, gems: 1 }]); // the events of these ticks
    assert_eq!(game.frame().singleton::<Score>().gems, 1);
    assert!(!game.frame().exists(gem));
}

/// Fails when the rules use something that is not in the frame, such as a `static`, the clock or a `HashMap`.
/// Saves, replays and network games need this. Play what your game can do here.
#[test]
fn the_same_input_gives_the_same_game() {
    let mut game = start();
    for input in [RIGHT, AWAY, Move { dx: -1, dz: 1 }] {
        game.hold(PLAYER, input);
        game.run(60);
    }
    game.check_replay();
}
