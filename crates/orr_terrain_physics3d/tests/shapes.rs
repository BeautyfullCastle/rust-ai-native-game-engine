//! Boxes and capsules resting, sliding and falling on the heightfield.
mod support;
use orr_fp::{fp, FPVec3, FP};
use orr_physics3d::{is_asleep, Collider};
use support::*;

#[test]
fn a_box_dropped_flat_rests_without_drift_and_sleeps() {
    let mut f = frame(&flat(9, FP::ONE), fp!(0.6), FP::ZERO);
    let start = v(fp!(3.7), fp!(2), fp!(4.2));
    let e = body(&mut f, cube(), start, upright());
    run(&mut f, 240);
    let b = get(&f, e);
    assert!((b.pos.y - FP::HALF).abs() < fp!(0.02), "{b:?}");
    assert!((b.pos.x - start.x).abs() < fp!(0.01), "{b:?}");
    assert!((b.pos.z - start.z).abs() < fp!(0.01), "{b:?}");
    assert!(b.rot.w.abs() > fp!(0.9999), "{b:?}");
    assert!(is_asleep(&f, e), "{b:?}");
}

#[test]
fn a_box_dropped_on_an_edge_or_corner_settles() {
    let tilts = [
        about(FPVec3::Z, 30),
        about(v(FP::ONE, fp!(0.4), fp!(0.7)).normalize_or_zero(), 50),
    ];
    for rot in tilts {
        let mut f = frame(&flat(17, FP::ONE), fp!(0.6), FP::ZERO);
        let e = body(&mut f, cube(), v(fp!(8.3), fp!(3), fp!(7.6)), rot);
        run(&mut f, 600);
        let b = get(&f, e);
        assert!((b.pos.y - FP::HALF).abs() < fp!(0.02), "{b:?}");
        // One of the box axes points up: it lies on a face.
        let up = [FPVec3::X, FPVec3::Y, FPVec3::Z].map(|a| b.rot.rotate_vec3(a).y.abs());
        assert!(up.iter().any(|&u| u > fp!(0.999)), "{b:?}");
        assert!(is_asleep(&f, e), "{b:?}");
    }
}

#[test]
fn a_box_on_a_30_degree_slope_slides_or_stays_by_friction() {
    let rise = fp!(0.57735);
    let slope = terrain(33, FP::ONE, |x, _| rise * FP::from_int(x as i32), |_, _| false);
    let normal = v(-rise, FP::ONE, FP::ZERO).normalize_or_zero();
    for (friction, stays) in [(fp!(1), true), (fp!(0.2), false)] {
        let mut f = frame(&slope, friction, FP::ZERO);
        let foot = v(fp!(20.3), rise * fp!(20.3), fp!(15.4));
        let start = foot + normal * fp!(0.505);
        let e = body(&mut f, cube(), start, about(FPVec3::Z, 30));
        f.get_mut::<Collider>(e).unwrap().friction = friction;
        run(&mut f, 120);
        let b = get(&f, e);
        let moved = (b.pos - start).length();
        if stays {
            assert!(moved < fp!(0.05), "{moved} {b:?}");
        } else {
            // g (sin 30 - 0.2 cos 30) t^2 / 2 is 6.4 after two seconds.
            assert!((moved - fp!(6.41)).abs() < fp!(0.4), "{moved} {b:?}");
        }
        assert!(((b.pos - foot).dot(normal) - FP::HALF).abs() < fp!(0.02), "{b:?}");
    }
}

#[test]
fn a_capsule_stands_lies_and_rolls() {
    let ground = flat(33, FP::ONE);
    let mut f = frame(&ground, fp!(0.6), FP::ZERO);
    let standing = body(&mut f, capsule(), v(fp!(4.3), fp!(1.2), fp!(4.6)), upright());
    let lying = body(&mut f, capsule(), v(fp!(12.3), fp!(1), fp!(4.6)), about(FPVec3::X, 90));
    run(&mut f, 240);
    let (s, l) = (get(&f, standing), get(&f, lying));
    assert!((s.pos.y - FP::ONE).abs() < fp!(0.02), "{s:?}");
    assert!(s.rot.w.abs() > fp!(0.999), "{s:?}");
    assert!((l.pos.y - FP::HALF).abs() < fp!(0.02), "{l:?}");
    assert!(l.rot.rotate_vec3(FPVec3::Y).y.abs() < fp!(0.01), "{l:?}");
    assert!(is_asleep(&f, standing) && is_asleep(&f, lying));

    let mut f = frame(&ground, fp!(0.8), FP::ZERO);
    let e = body(&mut f, capsule(), v(fp!(4), FP::HALF, fp!(8)), about(FPVec3::X, 90));
    let b = f.get_mut::<orr_physics3d::Body>(e).unwrap();
    b.vel.x = fp!(4);
    b.omega.z = fp!(-8);
    run(&mut f, 120);
    let b = get(&f, e);
    assert!(b.pos.x > fp!(10) && b.vel.x > fp!(3), "{b:?}");
    assert!((b.omega.z + b.vel.x * 2).abs() < fp!(0.3), "{b:?}");
    assert!((b.pos.y - FP::HALF).abs() < fp!(0.02), "{b:?}");
}

#[test]
fn fast_sliding_over_many_triangles_does_not_catch_or_jump() {
    for (shape, height, rot) in [
        (cube(), FP::HALF, upright()),
        (capsule(), FP::HALF, about(FPVec3::Z, 90)),
        (capsule(), FP::ONE, upright()),
    ] {
        let mut f = frame(&flat(65, FP::HALF), FP::ZERO, FP::ZERO);
        let e = body(&mut f, shape, v(fp!(2.1), height, fp!(13.3)), rot);
        let b = f.get_mut::<orr_physics3d::Body>(e).unwrap();
        // A diagonal path crosses cell edges and triangle diagonals.
        b.vel = v(fp!(15), FP::ZERO, fp!(2));
        b.inv_inertia = FPVec3::ZERO;
        f.get_mut::<Collider>(e).unwrap().friction = FP::ZERO;
        let mut scratch = orr_physics3d::Scratch::new();
        let mut worst = (FP::ZERO, FP::ZERO, FP::ZERO);
        for _ in 0..90 {
            step(&mut f, &mut scratch, 1);
            let b = get(&f, e);
            worst.0 = worst.0.max((b.pos.y - height).abs());
            worst.1 = worst.1.max(b.vel.y.abs());
            worst.2 = worst.2.max((b.vel.x - fp!(15)).abs());
        }
        assert!(
            worst.0 < fp!(0.005) && worst.1 < fp!(0.02) && worst.2 < fp!(0.01),
            "{} {} {}",
            worst.0,
            worst.1,
            worst.2
        );
    }
}
