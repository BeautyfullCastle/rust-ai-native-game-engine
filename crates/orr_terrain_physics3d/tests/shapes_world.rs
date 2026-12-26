//! Holes, cell borders, stacks, impacts, rollback and creation order.
mod support;
use orr_ecs::Frame;
use orr_fp::{fp, FPVec3, FP};
use orr_physics3d::{is_asleep, Body, Scratch, Shape};
use support::*;

#[test]
fn a_body_over_a_hole_falls_when_it_fits_and_is_held_when_it_does_not() {
    // A 2 by 2 hole over x and z in 4..6.
    let ground = terrain(11, FP::ONE, |_, _| FP::ZERO, |x, z| (4..6).contains(&x) && (4..6).contains(&z));
    let over = |height| v(fp!(5), height, fp!(5));
    for shape in [cube(), capsule()] {
        let mut f = frame(&ground, fp!(0.6), FP::ZERO);
        let e = body(&mut f, shape, over(fp!(1.5)), upright());
        run(&mut f, 120);
        assert!(get(&f, e).pos.y < fp!(-3), "{:?}", get(&f, e));
    }
    // Wider than the hole: the box stands on the rim, the capsule lies across it.
    for (shape, rot, height) in [
        (Shape::cuboid(fp!(1.5), fp!(0.5), fp!(1.5)), upright(), FP::HALF),
        (Shape::cuboid(fp!(1.2), fp!(0.3), fp!(0.4)), about(FPVec3::Y, 30), fp!(0.3)),
        (Shape::capsule(fp!(1.5), fp!(0.3)), about(FPVec3::Z, 90), fp!(0.3)),
    ] {
        let mut f = frame(&ground, fp!(0.6), FP::ZERO);
        let e = body(&mut f, shape, over(height + fp!(0.2)), rot);
        f.singleton_mut::<orr_physics3d::PhysicsState>().config.substeps = 16;
        run(&mut f, 240);
        let b = get(&f, e);
        assert!((b.pos.y - height).abs() < fp!(0.02), "{b:?}");
        assert!(is_asleep(&f, e), "{b:?}");
    }
}

#[test]
fn a_body_behaves_the_same_in_every_part_of_the_field() {
    let path = |x: FP| {
        let mut f = frame(&flat(65, FP::ONE), fp!(0.5), FP::ZERO);
        let start = v(x, fp!(2), x);
        let e = body(&mut f, cube(), start, about(v(FP::ONE, fp!(0.2), FP::ZERO).normalize_or_zero(), 30));
        f.get_mut::<Body>(e).unwrap().vel.x = fp!(6);
        let mut scratch = Scratch::new();
        (0..180)
            .map(|_| {
                step(&mut f, &mut scratch, 1);
                let b = get(&f, e);
                (b.pos - start, b.rot, b.vel)
            })
            .collect::<Vec<_>>()
    };
    // Whole cells apart, one path crossing the borders at 16 and the other at 48.
    assert_eq!(path(fp!(10.5)), path(fp!(42.5)));
}

#[test]
fn a_stack_of_five_boxes_stands() {
    let mut f = frame(&flat(9, FP::ONE), fp!(0.6), FP::ZERO);
    let stack: Vec<_> = (0..5)
        .map(|i| {
            let y = FP::HALF + FP::from_int(i) * fp!(1.001);
            body(&mut f, cube(), v(fp!(4.3), y, fp!(3.8)), upright())
        })
        .collect();
    run(&mut f, 360);
    for (i, &e) in stack.iter().enumerate() {
        let b = get(&f, e);
        assert!((b.pos.y - FP::HALF - FP::from_int(i as i32)).abs() < fp!(0.05), "{i} {b:?}");
        assert!((b.pos.x - fp!(4.3)).abs() < fp!(0.05), "{i} {b:?}");
        assert!((b.pos.z - fp!(3.8)).abs() < fp!(0.05), "{i} {b:?}");
        assert!(is_asleep(&f, e), "{i} {b:?}");
    }
}

#[test]
fn flat_landings_rebound_to_the_restitution_height() {
    for (shape, rot, rest) in [
        (cube(), upright(), FP::HALF),
        (capsule(), upright(), FP::ONE),
        (capsule(), about(FPVec3::X, 90), FP::HALF),
    ] {
        for e in [fp!(0.5), fp!(0.8), FP::ONE] {
            let mut f = frame(&flat(17, FP::ONE), FP::ZERO, e);
            let drop = fp!(4);
            let body_id = body(&mut f, shape, v(fp!(8.3), rest + drop, fp!(7.6)), rot);
            let mut scratch = Scratch::new();
            let (mut landed, mut peak) = (false, FP::ZERO);
            for _ in 0..200 {
                step(&mut f, &mut scratch, 1);
                let b = get(&f, body_id);
                landed |= b.vel.y > FP::ZERO;
                if landed {
                    peak = peak.max(b.pos.y - rest);
                    if b.vel.y < FP::ZERO {
                        break;
                    }
                }
            }
            let ratio = peak / (drop * e * e);
            assert!(ratio > fp!(0.96) && ratio < fp!(1.02), "{e} {ratio}");
        }
    }
}

#[test]
fn a_20_metre_per_second_body_does_not_pass_through() {
    for (shape, rot, rest) in [
        (cube(), upright(), FP::HALF),
        (cube(), about(v(FP::ONE, FP::ZERO, FP::ONE).normalize_or_zero(), 40), FP::HALF),
        (capsule(), upright(), FP::ONE),
        (capsule(), about(FPVec3::Z, 70), FP::HALF),
    ] {
        let mut f = frame(&flat(17, FP::ONE), fp!(0.6), FP::ZERO);
        let e = body(&mut f, shape, v(fp!(8.3), fp!(4), fp!(7.6)), rot);
        let config = &mut f.singleton_mut::<orr_physics3d::PhysicsState>().config;
        config.max_linear_speed = fp!(32);
        config.substeps = 16;
        f.get_mut::<Body>(e).unwrap().vel.y = fp!(-20);
        let mut scratch = Scratch::new();
        for _ in 0..300 {
            step(&mut f, &mut scratch, 1);
            assert!(get(&f, e).pos.y > rest - fp!(0.1), "{:?}", get(&f, e));
        }
        assert!(get(&f, e).pos.y < FP::ONE + fp!(0.05));
    }
}

/// Uneven ground with a hole, and a few mixed bodies that collide on it.
fn scene(order: [usize; 4]) -> (Frame, Vec<orr_ecs::Entity>) {
    let ground = terrain(
        13,
        FP::ONE,
        |x, z| FP::from_int((x % 3 + z % 2) as i32) * fp!(0.2),
        |x, z| x == 8 && z == 8,
    );
    let mut f = frame(&ground, fp!(0.6), fp!(0.2));
    // Far enough apart that no two bodies ever meet.
    let bodies = [
        (cube(), v(fp!(2.3), fp!(2), fp!(2.4)), about(FPVec3::Z, 20)),
        (capsule(), v(fp!(9.2), fp!(2.5), fp!(2.7)), about(FPVec3::X, 70)),
        (Shape::sphere(FP::HALF), v(fp!(2.6), fp!(2), fp!(9.4)), upright()),
        (cube(), v(fp!(8.7), fp!(3), fp!(8.9)), about(FPVec3::X, 35)),
    ];
    let mut ids = vec![None; 4];
    for i in order {
        let (shape, pos, rot) = bodies[i];
        ids[i] = Some(body(&mut f, shape, pos, rot));
    }
    (f, ids.into_iter().flatten().collect())
}

#[test]
fn creation_order_does_not_change_the_motion_of_separate_bodies() {
    let (mut a, first) = scene([0, 1, 2, 3]);
    let (mut b, second) = scene([3, 1, 0, 2]);
    run(&mut a, 180);
    run(&mut b, 180);
    for (&x, &y) in first.iter().zip(&second) {
        let (p, q) = (get(&a, x), get(&b, y));
        assert_eq!((p.pos, p.rot, p.vel, p.omega), (q.pos, q.rot, q.vel, q.omega));
    }
}

#[test]
fn restore_and_replay_give_the_same_checksums() {
    let (mut f, _) = scene([0, 1, 2, 3]);
    let mut scratch = Scratch::new();
    step(&mut f, &mut scratch, 30);
    let snapshot = f.to_bytes();
    let registry = f.registry().clone();
    let mut expected = Vec::new();
    for _ in 0..150 {
        step(&mut f, &mut scratch, 1);
        expected.push(f.checksum());
    }
    let mut restored = Frame::from_bytes(registry, &snapshot).unwrap();
    let mut fresh = Scratch::new();
    for checksum in expected {
        step(&mut restored, &mut fresh, 1);
        assert_eq!(restored.checksum(), checksum);
    }
}
