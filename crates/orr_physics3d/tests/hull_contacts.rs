//! Hull contacts in the pipeline: against a box of the same size, on a ramp,
//! in a stack, mixed with every other shape, and under queries.
#![deny(clippy::float_arithmetic)]
mod common;

use common::hulls::*;
use common::*;
use orr_ecs::{Entity, Frame};
use orr_fp::{fp, FPQuat, FPVec3, FP};
use orr_physics3d::{
    is_asleep, raycast, raycast_with_hulls, spawn_body, sphere_cast, sphere_cast_with_hulls, step, Body, Collider,
    QueryFilter, Scratch, Shape, BODY_DYNAMIC,
};

/// A tumbling body can come to rest anywhere within the contact margin (0.02)
/// above a surface, a box as much as a hull, or sink by the slop (0.01).
const REST: FP = fp!(0.02);

fn rest_height(f: &Frame, e: Entity, height: FP) {
    let b = body(f, e);
    assert!((b.pos.y - height).abs() < REST, "height {} instead of {height}", b.pos.y);
    assert!(b.vel.length() < fp!(0.05), "still moving at {}", b.vel.length());
}

/// A hull cube and a box of the same size, dropped with `turn`; returns where
/// both came to rest.
fn drop_cube_and_box(turn: FPQuat) -> (FPVec3, FPVec3) {
    let hulls = sample_hulls();
    let mut with_hull = new_frame();
    ground(&mut with_hull);
    let hull = spawn_hull(&mut with_hull, &hulls, CUBE, v3!(0, 1.5, 0), turn);
    let mut with_box = new_frame();
    ground(&mut with_box);
    let cube = spawn_box(&mut with_box, v3!(0, 1.5, 0), v3!(0.5, 0.5, 0.5));
    with_box.get_mut::<Body>(cube).unwrap().rot = turn;
    run_hulls(&mut with_hull, &hulls, 300);
    run(&mut with_box, &mut Scratch::new(), 300);
    rest_height(&with_hull, hull, FP::HALF);
    rest_height(&with_box, cube, FP::HALF);
    assert!(is_asleep(&with_hull, hull) && is_asleep(&with_box, cube));
    (body(&with_hull, hull).pos, body(&with_box, cube).pos)
}

#[test]
fn hull_cube_rests_like_a_box() {
    // A flat landing: the same place within 0.005.
    let (hull, solid_box) = drop_cube_and_box(FPQuat::from_axis_angle(FPVec3::Y, fp!(0.5)));
    assert!((hull - solid_box).length() < fp!(0.005), "hull at {hull:?}, box at {solid_box:?}");
    // A tumble onto a face: the manifolds differ point by point, so only the
    // rest height is the same and the place may drift.
    let turn = FPQuat::from_axis_angle(v3!(1, 0.3, 0.2).normalize_or_zero(), fp!(0.5));
    let (hull, solid_box) = drop_cube_and_box(turn);
    assert!((hull - solid_box).length() < fp!(0.25), "hull at {hull:?}, box at {solid_box:?}");
}

#[test]
fn every_hull_settles_on_the_ground() {
    let hulls = sample_hulls();
    for index in [CUBE, TETRAHEDRON, WEDGE, ROCK] {
        let mut f = new_frame();
        ground(&mut f);
        let turn = FPQuat::from_axis_angle(v3!(0.3, 1, 0.8).normalize_or_zero(), fp!(1.1));
        let e = spawn_hull(&mut f, &hulls, index, v3!(0, 1.5, 0), turn);
        run_hulls(&mut f, &hulls, 400);
        let b = body(&f, e);
        let rotation = orr_fp::FPMat3::from_quat(b.rot);
        let lowest = hulls.get(index).unwrap().vertices().iter().map(|&v| (b.pos + rotation.mul_vec(v)).y).min().unwrap();
        assert!(lowest.abs() < REST, "hull {index} lowest point {lowest}");
        assert!(is_asleep(&f, e), "hull {index} is awake at {:?} with {:?}", b.pos, b.vel);
    }
}

#[test]
fn hull_slides_down_a_slippery_ramp_and_holds_on_a_rough_one() {
    let hulls = sample_hulls();
    let tilt = FPQuat::from_axis_angle(FPVec3::Z, fp!(-0.3));
    let slide = |friction: FP| {
        let mut f = new_frame();
        let ramp = Collider::new(Shape::cuboid(fp!(20), fp!(0.5), fp!(3))).with_friction(friction);
        spawn_body(&mut f, Body::new_static(FPVec3::ZERO).with_rotation(tilt), ramp);
        let up = tilt.rotate_vec3(v3!(0, 1.01, 0));
        let e = spawn_hull(&mut f, &hulls, CUBE, up, tilt);
        f.get_mut::<Collider>(e).unwrap().friction = friction;
        run_hulls(&mut f, &hulls, 120);
        let along = tilt.conjugate().rotate_vec3(body(&f, e).pos);
        (along.x, along.y)
    };
    let (loose, height) = slide(FP::ZERO);
    // g sin(0.3) t^2 / 2 over two seconds.
    assert!((loose - fp!(5.91)).abs() < fp!(0.3), "slid {loose}");
    assert!((height - FP::ONE).abs() < REST, "height above the ramp {height}");
    let (held, _) = slide(fp!(0.8));
    assert!(held.abs() < fp!(0.05), "crept {held}");
}

#[test]
fn stack_of_hull_cubes_sleeps() {
    let hulls = sample_hulls();
    let mut f = new_frame();
    ground(&mut f);
    let stack: Vec<Entity> = (0..6)
        .map(|i| {
            let y = FP::HALF + FP::from_int(i) * fp!(1.002);
            spawn_hull(&mut f, &hulls, CUBE, FPVec3::new(FP::ZERO, y, FP::ZERO), FPQuat::IDENTITY)
        })
        .collect();
    let mut scratch = Scratch::with_hulls(hulls.clone());
    for _ in 0..600 {
        step(&mut f, &mut scratch);
    }
    for (i, &e) in stack.iter().enumerate() {
        rest_height(&f, e, FP::HALF + FP::from_int(i as i32));
        assert!(is_asleep(&f, e), "body {i} is awake");
        assert!(body(&f, e).pos.x.abs() < fp!(0.05) && body(&f, e).pos.z.abs() < fp!(0.05));
    }
}

#[test]
fn mixed_pairs_come_to_rest_without_sinking() {
    let hulls = sample_hulls();
    // Each pair: a static hull cube or other shape, and a body dropped on it.
    let lower = hulls.shape(CUBE).unwrap();
    let uppers: [(&str, Shape, FP); 5] = [
        ("sphere", Shape::sphere(fp!(0.4)), fp!(0.4)),
        ("capsule", Shape::capsule(fp!(0.4), fp!(0.3)), fp!(0.7)),
        ("box", Shape::cuboid(fp!(0.4), fp!(0.3), fp!(0.4)), fp!(0.3)),
        ("hull", hulls.shape(CUBE).unwrap(), fp!(0.5)),
        ("wedge", hulls.shape(WEDGE).unwrap(), fp!(0.4) - fp!(0.133333)),
    ];
    for (name, shape, half_height) in uppers {
        for below in [lower, Shape::cuboid(FP::HALF, FP::HALF, FP::HALF)] {
            let mut f = new_frame();
            spawn_body(&mut f, Body::new_static(FPVec3::ZERO), Collider::new(below));
            let mass = match hulls.get(shape.hull).filter(|_| shape.kind == orr_physics3d::SHAPE_HULL) {
                Some(hull) => hull.mass_data(FP::ONE),
                None => shape.mass_data(FP::ONE),
            };
            // The wedge origin is its center of mass, below the middle.
            let rest = if name == "wedge" { FP::HALF + fp!(0.266667) } else { FP::HALF + half_height };
            let start = v3!(0, 0, 0) + FPVec3::new(FP::ZERO, rest + fp!(0.1), FP::ZERO);
            let e = spawn_body(&mut f, Body::from_mass(start, mass), Collider::new(shape));
            run_hulls(&mut f, &hulls, 240);
            let b = body(&f, e);
            assert_eq!(b.kind, BODY_DYNAMIC);
            assert!((b.pos.y - rest).abs() < REST, "{name} on kind {}: {} not {rest}", below.kind, b.pos.y);
            assert!(b.vel.length() < fp!(0.05), "{name} on kind {} moves at {}", below.kind, b.vel.length());
        }
    }
}

#[test]
fn capsule_lies_flat_and_sphere_rolls_off_an_edge() {
    let hulls = sample_hulls();
    let mut f = new_frame();
    let fixed = spawn_hull(&mut f, &hulls, CUBE, FPVec3::ZERO, FPQuat::IDENTITY);
    *f.get_mut::<Body>(fixed).unwrap() = Body::new_static(FPVec3::ZERO);
    let lying = FPQuat::from_axis_angle(FPVec3::Z, FP::HALF_PI);
    let capsule = spawn_capsule(&mut f, v3!(0, 0.9, 0), fp!(0.45), fp!(0.2), lying);
    let sphere = spawn_sphere(&mut f, v3!(0.6, 1.6, 0), fp!(0.3));
    run_hulls(&mut f, &hulls, 100);
    rest_height(&f, capsule, fp!(0.7));
    assert!(body(&f, sphere).pos.x > fp!(0.6), "the sphere should leave the edge: {:?}", body(&f, sphere).pos);
}

#[test]
fn a_missing_hull_or_set_gives_no_contacts_and_no_hits() {
    let hulls = sample_hulls();
    for broken in [false, true] {
        let mut f = new_frame();
        ground(&mut f);
        let e = spawn_hull(&mut f, &hulls, CUBE, v3!(0, 0.6, 0), FPQuat::IDENTITY);
        if broken {
            f.get_mut::<Collider>(e).unwrap().shape.hull = 999;
            run_hulls(&mut f, &hulls, 60);
        } else {
            run(&mut f, &mut Scratch::new(), 60);
        }
        assert!(body(&f, e).pos.y < FP::ZERO, "it should fall through: {}", body(&f, e).pos.y);
        // From below, the fallen body is in front of the ground.
        let (below, up, filter) = (v3!(0, -30, 0), FPVec3::Y, QueryFilter::default());
        let with_set = raycast_with_hulls(&mut f, &hulls, below, up, fp!(100), filter).map(|hit| hit.entity);
        assert_eq!(with_set == Some(e), !broken, "a valid index is hit, a missing one is not");
        let without_set = raycast(&mut f, below, up, fp!(100), filter).map(|hit| hit.entity);
        assert!(without_set.is_some_and(|hit| hit != e), "only the ground without a set");
    }
}

#[test]
fn queries_match_the_box_of_the_same_size() {
    let hulls = sample_hulls();
    let turn = FPQuat::from_axis_angle(v3!(0.2, 1, 0.4).normalize_or_zero(), fp!(0.6));
    let mut with_hull = new_frame();
    spawn_hull(&mut with_hull, &hulls, CUBE, v3!(1, 2, 3), turn);
    let mut with_box = new_frame();
    let cube = spawn_box(&mut with_box, v3!(1, 2, 3), v3!(0.5, 0.5, 0.5));
    with_box.get_mut::<Body>(cube).unwrap().rot = turn;
    let filter = QueryFilter::default();
    let mut rng = orr_fp::FrameRng::new(11);
    let (mut hits, mut misses) = (0, 0);
    for i in 0..600 {
        let mut near = |reach: FP| FPVec3::new(rng.range_fp(-reach, reach), rng.range_fp(-reach, reach), rng.range_fp(-reach, reach));
        let origin = v3!(1, 2, 3) + near(fp!(3));
        let direction = v3!(1, 2, 3) + near(fp!(1.2)) - origin;
        let radius = if i % 3 == 0 { FP::ZERO } else { fp!(0.3) };
        let (a, b) = if radius == FP::ZERO {
            (
                raycast_with_hulls(&mut with_hull, &hulls, origin, direction, fp!(20), filter),
                raycast(&mut with_box, origin, direction, fp!(20), filter),
            )
        } else {
            (
                sphere_cast_with_hulls(&mut with_hull, &hulls, origin, direction, fp!(20), radius, filter),
                sphere_cast(&mut with_box, origin, direction, fp!(20), radius, filter),
            )
        };
        match (a, b) {
            (Some(a), Some(b)) => {
                hits += 1;
                assert!((a.distance - b.distance).abs() < fp!(0.01), "ray {i}: {a:?} {b:?}");
                assert!((a.point - b.point).length() < fp!(0.03), "ray {i}: {a:?} {b:?}");
                assert!((a.normal - b.normal).length() < fp!(0.05), "ray {i}: {a:?} {b:?}");
            }
            (None, None) => misses += 1,
            other => panic!("ray {i} from {origin:?} along {direction:?} disagrees: {other:?}"),
        }
    }
    assert!(hits > 200 && misses > 20, "{hits} hits, {misses} misses");
}

#[test]
fn a_mixed_pile_settles_above_the_floor() {
    let hulls = sample_hulls();
    let mut f = hull_pile(&hulls, 36);
    run_hulls(&mut f, &hulls, 900);
    let (mut count, mut awake) = (0, 0);
    for (e, (b,)) in f.query::<(&Body,)>().filter(|(_, (b,))| b.kind == BODY_DYNAMIC) {
        count += 1;
        assert!(b.pos.y > fp!(0.1) && b.pos.x.abs() < fp!(3) && b.pos.z.abs() < fp!(3), "{e:?} at {:?}", b.pos);
        assert!(b.vel.length() < FP::ONE, "{e:?} still at speed {}", b.vel.length());
        awake += i32::from(b.sleep & orr_physics3d::SLEEP_FLAG == 0);
    }
    println!("{awake} of {count} awake");
    assert!(count == 36 && awake <= count / 3, "{awake} of {count} awake");
}

#[test]
fn small_bodies_rest_on_a_hull_at_the_size_limit() {
    let build = |half| orr_physics3d::Hull::from_points(&box_points(half)).unwrap();
    let hulls = std::sync::Arc::new(orr_physics3d::HullSet::new(vec![build(v3!(100, 2, 100)), build(v3!(0.1, 0.1, 0.1))]));
    let mut f = new_frame();
    let slab = spawn_hull(&mut f, &hulls, 0, v3!(0, -2, 0), FPQuat::IDENTITY);
    *f.get_mut::<Body>(slab).unwrap() = Body::new_static(v3!(0, -2, 0));
    let small = spawn_hull(&mut f, &hulls, 1, v3!(90, 0.5, -90), FPQuat::IDENTITY);
    let sphere = spawn_sphere(&mut f, v3!(-90, 0.6, 90), fp!(0.2));
    run_hulls(&mut f, &hulls, 180);
    rest_height(&f, small, fp!(0.1));
    rest_height(&f, sphere, fp!(0.2));
}
