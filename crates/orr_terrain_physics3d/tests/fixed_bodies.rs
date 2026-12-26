//! Static and kinematic bodies in a terrain world.

mod support;

use orr_ecs::{Entity, Frame};
use orr_fp::{fp, FPVec3, FP};
use orr_physics3d::{is_asleep, set_velocity, Body, Collider, Scratch, Shape};
use orr_terrain_physics3d::terrain_step;
use support::*;

fn add(f: &mut Frame, mut b: Body, shape: Shape) -> Entity {
    b.rot = upright();
    orr_physics3d::spawn_body(f, b, Collider::new(shape).with_filter(1, 3))
}

fn world() -> Frame {
    frame(&flat(33, FP::ONE), fp!(0.6), FP::ZERO)
}

fn near(a: FP, b: FP) {
    assert!((a - b).abs() < fp!(0.03), "{a} != {b}");
}

#[test]
fn a_sunk_wall_longer_than_the_dynamic_limit_stops_a_crate() {
    let mut f = world();
    let at = v(fp!(20), FP::ZERO, fp!(16));
    let wall = add(&mut f, Body::new_static(at), Shape::cuboid(FP::HALF, FP::ONE, fp!(12)));
    let mut b = Body::new_dynamic(v(fp!(16), FP::HALF, fp!(16)), &cube(), FP::ONE);
    b.vel = v(fp!(6), FP::ZERO, FP::ZERO);
    let e = add(&mut f, b, cube());
    run(&mut f, 240);
    assert_eq!(get(&f, wall).pos, at);
    let p = get(&f, e).pos;
    assert!(p.x > fp!(17) && p.x < fp!(19.05), "{}", p.x);
    near(p.y, FP::HALF);
}

#[test]
fn a_body_on_a_static_box_on_terrain_falls_asleep() {
    let mut f = world();
    let bridge = Shape::cuboid(fp!(2), FP::HALF, fp!(2));
    add(&mut f, Body::new_static(v(fp!(16), fp!(0.25), fp!(16))), bridge);
    let e = body(&mut f, cube(), v(fp!(16), fp!(2), fp!(16)), upright());
    let ball = body(&mut f, Shape::sphere(FP::HALF), v(fp!(17.2), fp!(2), fp!(17)), upright());
    run(&mut f, 300);
    assert!(is_asleep(&f, e) && is_asleep(&f, ball));
    near(get(&f, e).pos.y, fp!(1.25));
    let before = get(&f, e);
    // a restored sleeper is supported by the box alone
    run(&mut f, 1);
    assert_eq!(get(&f, e), before);
}

#[test]
fn a_sleeper_on_a_kinematic_platform_wakes_and_rides() {
    for velocity in [v(FP::ONE, FP::ZERO, FP::ZERO), v(FP::ZERO, FP::ONE, FP::ZERO)] {
        let mut f = world();
        let slab = Shape::cuboid(fp!(2), fp!(0.25), fp!(2));
        let start = v(fp!(16), fp!(2), fp!(16));
        let platform = add(&mut f, Body::new_kinematic(start), slab);
        let e = body(&mut f, cube(), v(fp!(16), fp!(3), fp!(16)), upright());
        let mut scratch = Scratch::new();
        step(&mut f, &mut scratch, 180);
        assert!(is_asleep(&f, e));
        set_velocity(&mut f, platform, velocity, FPVec3::ZERO);
        step(&mut f, &mut scratch, 60);
        assert!(!is_asleep(&f, e));
        let moved = get(&f, platform).pos - start;
        near(moved.x + moved.y, FP::ONE);
        let p = get(&f, e).pos;
        near(p.y, get(&f, platform).pos.y + fp!(0.75));
        assert!((p.x - get(&f, platform).pos.x).abs() < fp!(0.2), "{}", p.x);
    }
}

#[test]
fn a_kinematic_body_moves_through_the_terrain() {
    let mut f = world();
    let mut b = Body::new_kinematic(v(fp!(10), FP::ONE, fp!(16)));
    b.vel = v(FP::ZERO, -FP::ONE, FP::ZERO);
    let e = add(&mut f, b, cube());
    run(&mut f, 180);
    near(get(&f, e).pos.y, fp!(-2));
}

#[test]
fn fixed_bodies_take_the_sizes_of_ordinary_physics() {
    let huge = Shape::cuboid(fp!(1000), FP::HALF, fp!(1000));
    let mut f = world();
    add(&mut f, Body::new_static(v(fp!(16), FP::ZERO, fp!(16))), huge);
    add(&mut f, Body::new_static(v(fp!(4), FP::ONE, fp!(4))), Shape::sphere(fp!(0.05)));
    add(&mut f, Body::new_kinematic(v(fp!(8), fp!(40), fp!(8))), Shape::capsule(fp!(900), fp!(100)));
    let shapes = [cube(), capsule(), Shape::sphere(FP::HALF)];
    let crates: Vec<Entity> = (0..3)
        .map(|i| body(&mut f, shapes[i], v(FP::from_int(20 + 2 * i as i32), fp!(3), fp!(24)), upright()))
        .collect();
    run(&mut f, 120);
    for e in crates {
        assert!(get(&f, e).pos.y > fp!(0.95), "{}", get(&f, e).pos.y);
    }

    let refused = [
        (Body::new_static(FPVec3::ZERO), Shape::cuboid(fp!(1001), FP::HALF, FP::HALF)),
        (Body::new_static(FPVec3::ZERO), Shape::sphere(fp!(0.04))),
        (Body::new_kinematic(FPVec3::ZERO), Shape::capsule(fp!(901), fp!(100))),
        (
            Body::new_static(FPVec3::ZERO),
            Shape { hull: 1, ..Shape::cuboid(FP::ONE, FP::ONE, FP::ONE) },
        ),
    ];
    for (b, shape) in refused {
        let mut f = world();
        add(&mut f, b, shape);
        let before = f.to_bytes();
        assert!(terrain_step(&mut f, &mut Scratch::new()).is_err(), "{shape:?}");
        assert_eq!(f.to_bytes(), before);
    }
}
