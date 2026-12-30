//! Step 3 without a window: two local slots steer their own squares, and two runs agree.

mod common;

use common::chase;
use orr_app::{FrameView, RulesTest};
use orr_sim::{fp, Entity, PlayerLink, PlayerSlot, FP};
use star_pick::step3::{Move, Pos, Score, Star, StarPick, PLAYERS};

const ONE: PlayerSlot = PlayerSlot(0);
const TWO: PlayerSlot = PlayerSlot(1);

fn start() -> RulesTest<StarPick> {
    RulesTest::from_setup((), PLAYERS)
}

/// The entity and the position of the player of `slot`.
fn player(frame: FrameView<'_>, slot: PlayerSlot) -> (Entity, (FP, FP)) {
    let (entity, _) = frame.iter::<PlayerLink>().find(|(_, link)| link.player == slot).expect("a player for the slot");
    let pos = frame.get::<Pos>(entity).unwrap();
    (entity, (pos.x, pos.y))
}

#[test]
fn the_two_slots_move_independently() {
    let mut game = start();
    let start = [player(game.frame(), ONE).1, player(game.frame(), TWO).1];
    assert_ne!(start[0], start[1], "each player starts on its own place");

    // Slot 0 walks right, slot 1 walks up.
    game.hold(ONE, Move { dx: 1, dy: 0 });
    game.hold(TWO, Move { dx: 0, dy: 1 });
    game.run(10);
    let (one, two) = (player(game.frame(), ONE).1, player(game.frame(), TWO).1);
    let ten_steps = fp!(0.1).mul_int(10);
    assert_eq!(one, (start[0].0 + ten_steps, start[0].1), "10 ticks to the right");
    assert_eq!(two, (start[1].0, start[1].1 + ten_steps), "10 ticks up");

    // Now only slot 1 keeps its input: slot 0 stands still.
    game.hold(ONE, Move::default());
    game.run(10);
    assert_eq!(player(game.frame(), ONE).1, one);
    assert_ne!(player(game.frame(), TWO).1, two);
}

#[test]
fn each_slot_scores_for_its_own_player() {
    let mut game = start();
    let mut picked_by = [0u32; 2];
    for _ in 0..1200 {
        // Slot 0 chases the nearest star. Slot 1 never moves, but a star can appear near it.
        let frame = game.frame();
        let at = |e| frame.get::<Pos>(e).map(|pos| (pos.x, pos.y)).unwrap();
        let stars: Vec<_> = frame.iter::<Star>().map(|(star, _)| at(star)).collect();
        let (dx, dy) = chase(player(frame, ONE).1, &stars);
        game.hold(ONE, Move { dx, dy });
        for event in game.run(1) {
            picked_by[event.slot as usize] += 1;
        }
    }
    let frame = game.frame();
    let points = |slot| frame.get::<Score>(player(frame, slot).0).unwrap().points;
    assert!(points(ONE) >= 5, "the chasing player scored: {}", points(ONE));
    assert_eq!(picked_by, [points(ONE), points(TWO)], "every event names the player whose score went up");
    assert!(points(ONE) > points(TWO), "the player who walks to the stars scores more than the one who waits");
}

#[test]
fn two_runs_end_the_same() {
    let mut game = start();
    for tick in 0..600 {
        game.hold(ONE, Move { dx: tick / 40 % 3 - 1, dy: 1 });
        game.hold(TWO, Move { dx: -1, dy: tick / 25 % 3 - 1 });
        game.run(1);
    }
    game.check_replay();
}
