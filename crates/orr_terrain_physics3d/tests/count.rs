//! The largest admitted number of bodies.

mod support;

use orr_fp::{fp, FPQuat, FP};
use orr_physics3d::{Scratch, Shape};
use orr_terrain_physics3d::MAX_TERRAIN_BODIES;
use support::*;

#[test]
fn the_largest_body_count_lands_on_the_terrain() {
    let mut f = frame(&flat(65, FP::ONE), fp!(0.6), FP::ZERO);
    let bodies: Vec<_> = (0..MAX_TERRAIN_BODIES)
        .map(|i| {
            let shape = match i % 3 {
                0 => Shape::sphere(FP::HALF),
                1 => cube(),
                _ => capsule(),
            };
            let at = |n: u32| FP::from_int(4 + 2 * n as i32);
            // the capsules start upright and reach one unit below their center
            body(&mut f, shape, v(at(i % 23), fp!(1.1), at(i / 23)), FPQuat::IDENTITY)
        })
        .collect();
    let mut scratch = Scratch::new();
    step(&mut f, &mut scratch, 40);
    assert_eq!(scratch.stats().bodies, MAX_TERRAIN_BODIES + 1);
    for e in bodies {
        let y = get(&f, e).pos.y;
        assert!(y > fp!(0.4) && y < fp!(1.2), "{y}");
    }
}
