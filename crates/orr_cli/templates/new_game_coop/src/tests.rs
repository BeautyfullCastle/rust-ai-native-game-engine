//! Tests of the rules: `cargo test --profile iterate`. They play the level without a window or a network.

use orr_app::RulesTest;
use orr_sim::RawPlayerSignal;

use super::*;

const ONE: PlayerSlot = PlayerSlot(0);
const TWO: PlayerSlot = PlayerSlot(1);
const RIGHT: Move = Move { dx: 1, dy: 0 };

fn start() -> RulesTest<Together> {
    RulesTest::new(include_str!("../scenes/level.scene.yaml"), scene_types, PLAYERS)
}

/// Puts an entity where another one is.
fn put(game: &mut RulesTest<Together>, name: &str, on: &str) {
    let (entity, on) = (game.entity(name), game.entity(on)); // names in the scene file
    game.edit(|frame| {
        let at = *frame.get::<Pos>(on).unwrap();
        *frame.get_mut::<Pos>(entity).unwrap() = at;
    });
}

fn points(game: &RulesTest<Together>) -> [u32; 2] {
    ["player_1", "player_2"].map(|name| game.frame().get::<Player>(game.entity(name)).unwrap().points)
}

#[test]
fn a_big_coin_waits_for_both_players_and_pays_both() {
    let mut game = start();
    put(&mut game, "player_1", "big_coin");
    assert!(game.run(5).is_empty()); // no events in these ticks
    put(&mut game, "player_2", "big_coin");
    let at = *game.frame().get::<Pos>(game.entity("big_coin")).unwrap();
    assert_eq!(game.run(5), [Picked { at, value: 3 }]);
    assert_eq!(points(&game), [3, 3]);
}

#[test]
fn a_player_without_a_connection_stands_still_and_can_come_back() {
    let mut game = start();
    let player = game.entity("player_2");
    let x = |game: &RulesTest<Together>| game.frame().get::<Pos>(player).unwrap().x;
    let before = x(&game);
    game.hold(TWO, RIGHT); // until the next `hold`
    game.signal(RawPlayerSignal::disconnected(TWO));
    game.run(10); // ticks
    assert_eq!(x(&game), before);
    game.signal(RawPlayerSignal::reconnected(TWO));
    game.run(10);
    assert_eq!(x(&game), before + STEP.mul_int(10));
}

#[test]
fn each_player_can_start_a_new_round() {
    let mut game = start();
    put(&mut game, "player_1", "coin_left");
    game.run(1);
    assert_eq!(points(&game), [1, 0]);
    game.send(TWO, Restart { unused: 0 });
    game.run(1);
    assert_eq!(points(&game), [0, 0]);
}

/// Fails when the rules use something that is not in the frame, such as a `static`, the clock or a `HashMap`.
/// The two windows of a network game would then show different games. Play what your game can do here.
#[test]
fn the_same_input_gives_the_same_game() {
    let mut game = start();
    for input in [RIGHT, Move { dx: 0, dy: 1 }, Move { dx: -1, dy: -1 }] {
        game.hold(ONE, input);
        game.hold(TWO, Move { dx: -input.dx, dy: input.dy });
        game.run(60);
    }
    game.send(ONE, Restart { unused: 0 });
    game.run(60);
    game.check_replay();
}
