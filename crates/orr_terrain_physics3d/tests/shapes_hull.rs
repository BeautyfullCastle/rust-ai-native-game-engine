//! Convex hulls on the heightfield need the hull set of the scratch.
mod support;
use orr_fp::{fp, FPVec3, FP};
use orr_physics3d::{is_asleep, Collider, Hull, HullSet, Scratch};
use std::sync::Arc;
use support::*;

/// An uneven stone with a flat bottom.
fn rock() -> Arc<HullSet> {
    let h = FP::HALF;
    let points = [
        v(-h, -h, -h),
        v(h, -h, -h),
        v(-h, -h, h),
        v(h, -h, h),
        v(fp!(-0.3), h, fp!(-0.2)),
        v(fp!(0.4), fp!(0.3), fp!(0.1)),
        v(FP::ZERO, fp!(0.4), fp!(0.4)),
    ];
    Arc::new(HullSet::new(vec![Hull::from_points(&points).unwrap()]))
}

#[test]
fn a_hull_settles_on_flat_ground_and_on_a_rim_and_needs_its_hull_set() {
    let hulls = rock();
    let ground = terrain(9, FP::ONE, |_, _| FP::ZERO, |x, z| x == 6 && z == 6);
    let mut f = frame(&ground, fp!(0.6), FP::ZERO);
    let shape = hulls.shape(0).unwrap();
    let tilt = about(v(FP::ONE, FP::ZERO, fp!(0.5)).normalize_or_zero(), 20);
    let mut spawn = |pos, rot| {
        let mut b = hulls.body(pos, 0, FP::ONE).unwrap();
        b.rot = rot;
        let collider = Collider::new(shape).with_filter(1, 3);
        orr_physics3d::spawn_body(&mut f, b, collider)
    };
    let flat = spawn(v(fp!(2.3), fp!(2), fp!(2.6)), tilt);
    // Wider than the one cell hole under it.
    let rim = spawn(v(fp!(6.5), fp!(1), fp!(6.5)), upright());
    f.singleton_mut::<orr_physics3d::PhysicsState>().config.substeps = 16;
    let before = f.to_bytes();
    assert!(orr_terrain_physics3d::terrain_step(&mut f, &mut Scratch::new()).is_err());
    assert_eq!(before, f.to_bytes());
    let mut scratch = Scratch::with_hulls(hulls.clone());
    step(&mut f, &mut scratch, 400);
    for e in [flat, rim] {
        assert!(is_asleep(&f, e), "{:?}", get(&f, e));
        assert!(get(&f, e).pos.y > fp!(0.1), "{:?}", get(&f, e));
    }
    orr_terrain_physics3d::validate_frame_with_hulls(&f, Some(&hulls)).unwrap();
}

#[test]
fn a_ridge_holds_a_box_and_a_capsule_across_it() {
    let ridge = terrain(5, FP::ONE, |x, _| if x == 2 { FP::ONE } else { FP::ZERO }, |_, _| false);
    for (shape, rot, height) in [
        (orr_physics3d::Shape::cuboid(fp!(1.5), fp!(0.3), fp!(0.5)), upright(), fp!(1.3)),
        (orr_physics3d::Shape::capsule(fp!(1.2), fp!(0.4)), about(FPVec3::Z, 90), fp!(1.4)),
    ] {
        let mut f = frame(&ridge, fp!(0.8), FP::ZERO);
        let e = body(&mut f, shape, v(fp!(2), height + fp!(0.1), fp!(2.3)), rot);
        f.singleton_mut::<orr_physics3d::PhysicsState>().config.substeps = 16;
        run(&mut f, 60);
        let b = get(&f, e);
        assert!((b.pos.y - height).abs() < fp!(0.03), "{b:?}");
    }
}
