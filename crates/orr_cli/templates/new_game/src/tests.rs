//! Tests of the rules: `cargo test --profile iterate`. They play the level without a window.

use orr_app::RulesTest;

use super::*;

const PLAYER: PlayerSlot = PlayerSlot(0);
const RIGHT: Move = Move { dx: 1, dy: 0 };
const STAY: Move = Move { dx: 0, dy: 0 };

fn start() -> RulesTest<Collect> {
    RulesTest::new(include_str!("../scenes/level.scene.yaml"), scene_types, 1) // one player
}

#[test]
fn the_keys_move_the_player_until_the_edge_of_the_field() {
    let mut game = start();
    let player = game.entity("player"); // a name in the scene file
    game.hold(PLAYER, RIGHT); // until the next `hold`
    game.run(10); // ticks
    assert_eq!(game.frame().get::<Pos>(player).unwrap().x, STEP.mul_int(10));
    game.run(600);
    assert_eq!(game.frame().get::<Pos>(player).unwrap().x, HALF);
}

#[test]
fn a_coin_gives_its_value_once() {
    let mut game = start();
    let (player, coin) = (game.entity("player"), game.entity("coin_left"));
    let at = *game.frame().get::<Pos>(coin).unwrap();
    // Set up what the test is about: the player stands on a coin worth 3.
    game.edit(|frame| {
        *frame.get_mut::<Pos>(player).unwrap() = at;
        frame.get_mut::<Coin>(coin).unwrap().value = 3;
    });
    assert_eq!(game.run(5), [Picked { at, value: 3 }]); // the events of these ticks
    assert_eq!(game.frame().get::<Score>(player).unwrap().points, 3);
    assert!(!game.frame().exists(coin));
}

#[test]
fn new_coins_come_up_to_the_limit() {
    let mut game = start();
    let player = game.entity("player");
    // Without a player nobody takes them.
    game.edit(|frame| {
        frame.despawn(player);
    });
    game.run(600);
    assert_eq!(game.frame().count::<Coin>(), MAX_COINS);
}

/// Fails when the rules use something that is not in the frame, such as a `static`, the clock or a `HashMap`.
/// Saves, replays and network games need this. Play what your game can do here.
#[test]
fn the_same_input_gives_the_same_game() {
    let mut game = start();
    for input in [RIGHT, Move { dx: 0, dy: -1 }, Move { dx: -1, dy: 1 }, STAY] {
        game.hold(PLAYER, input);
        game.run(60);
    }
    game.check_replay();
}
