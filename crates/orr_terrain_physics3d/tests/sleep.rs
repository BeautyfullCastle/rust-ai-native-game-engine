//! Piles on uneven terrain come to sleep.

mod support;

use orr_fp::{fp, FPVec3, FP};
use orr_physics3d::{is_asleep, Scratch};
use support::*;

#[test]
fn a_box_pile_in_a_bumpy_bowl_falls_asleep() {
    let mut state = 7932u64;
    let mut next = move |n: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n) as i64
    };
    let heights: Vec<FP> = (0..25 * 25)
        .map(|i| {
            let (x, z) = (i % 25 - 12, i / 25 - 12);
            FP::from_ratio(i64::from(x * x + z * z), 40) + FP::from_ratio(next(60), 100)
        })
        .collect();
    let ground = terrain(25, FP::ONE, move |x, z| heights[(z * 25 + x) as usize], |_, _| false);
    let mut frame = frame(&ground, fp!(0.6), FP::ZERO);
    let mut boxes = vec![];
    for i in 0..40i64 {
        let axis = FPVec3::new(FP::from_raw((next(9) - 4) << 16), FP::ONE, FP::from_raw((next(9) - 4) << 16));
        let at = v(
            FP::from_ratio(1200 + (i % 3 - 1) * 220 + next(20), 100),
            FP::from_ratio(300 + (i / 9) * 230, 100),
            FP::from_ratio(1200 + ((i / 3) % 3 - 1) * 220 + next(20), 100),
        );
        let turn = next(180) as i32;
        boxes.push(body(&mut frame, cube(), at, about(axis.normalize_or_zero(), turn)));
    }
    let mut scratch = Scratch::new();
    for tick in 0..900 {
        orr_terrain_physics3d::terrain_step(&mut frame, &mut scratch).unwrap_or_else(|e| panic!("tick {tick}: {e}"));
    }
    let awake = boxes.iter().filter(|&&e| !is_asleep(&frame, e)).count();
    assert_eq!(awake, 0, "boxes still awake");
}
