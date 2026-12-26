//! Fast landings and presses must neither refuse the step nor put a body through the ground.

mod support;

use orr_ecs::{Entity, Frame};
use orr_fp::{fp, FPVec3, FP};
use orr_physics3d::{Body, Collider, Hull, HullSet, PhysicsState, Scratch, Shape, SHAPE_HULL};
use orr_terrain::Terrain;
use orr_terrain_physics3d::*;
use std::sync::Arc;
use support::*;

/// An octahedron of inner radius about 0.55.
fn hulls() -> Arc<HullSet> {
    let (h, o) = (fp!(0.95), FP::ZERO);
    let points = [v(h, o, o), v(-h, o, o), v(o, h, o), v(o, -h, o), v(o, o, h), v(o, o, -h)];
    Arc::new(HullSet::new(vec![Hull::from_points(&points).unwrap()]))
}

/// Shape and inner radius of the four dynamic kinds.
fn shapes(set: &HullSet) -> [(&'static str, Shape, FP); 4] {
    [
        ("sphere", Shape::sphere(FP::HALF), FP::HALF),
        ("box", cube(), FP::HALF),
        ("capsule", capsule(), FP::HALF),
        ("hull", set.shape(0).unwrap(), fp!(0.54)),
    ]
}

fn spawn(f: &mut Frame, set: &HullSet, shape: Shape, pos: FPVec3) -> Entity {
    let body = if shape.kind == SHAPE_HULL {
        set.body(pos, shape.hull, FP::ONE).unwrap()
    } else {
        Body::new_dynamic(pos, &shape, FP::ONE)
    };
    orr_physics3d::spawn_body(f, body, Collider::new(shape).with_filter(1, 3))
}

fn cap(f: &mut Frame, speed: i32) {
    f.singleton_mut::<PhysicsState>().config.max_linear_speed = FP::from_int(speed.max(16));
}

/// Flat ground, a gentle slope, and a one unit step between two levels.
fn grounds() -> [(&'static str, Terrain, fn(FP) -> FP); 3] {
    [
        ("flat", flat(33, FP::ONE), |_| FP::ZERO),
        ("slope", terrain(33, FP::ONE, |x, _| FP::from_int(x as i32) * fp!(0.25), |_, _| false), |x| x * fp!(0.25)),
        ("levels", terrain(33, FP::ONE, |x, _| if x > 16 { FP::ONE } else { FP::ZERO }, |_, _| false), |x| (x - fp!(16)).clamp(FP::ZERO, FP::ONE)),
    ]
}

#[test]
fn fast_bodies_land_and_rest_on_every_ground() {
    let set = hulls();
    for (ground, t, height) in grounds() {
        for (name, shape, inner) in shapes(&set) {
            for speed in [20, 40, 80, 160] {
                // in a cell, on a grid vertex, and at the outer rim of the level
                for (x, z) in [(fp!(12.3), fp!(12.7)), (fp!(16), fp!(16)), (fp!(12), fp!(1.5))] {
                    let case = format!("{ground} {name} {speed} at {x},{z}");
                    let mut f = frame(&t, fp!(0.8), FP::ZERO);
                    cap(&mut f, speed);
                    let e = spawn(&mut f, &set, shape, v(x, height(x) + fp!(4), z));
                    f.get_mut::<Body>(e).unwrap().vel.y = -FP::from_int(speed);
                    let mut scratch = Scratch::with_hulls(set.clone());
                    for tick in 0..400 {
                        terrain_step(&mut f, &mut scratch)
                            .unwrap_or_else(|error| panic!("{case} tick {tick}: {error}"));
                        let b = get(&f, e);
                        let above = b.pos.y - height(b.pos.x);
                        // a ball rolls down the slope and off its edge
                        let over = b.pos.x > FP::ONE && b.pos.z > FP::ONE;
                        assert!(!over || above > inner * fp!(0.6), "{case} tick {tick}: {above}");
                        // an off-center hit on a slope or a step tumbles the body and lifts its center
                        assert!(ground != "flat" || b.vel.y < fp!(2.5), "{case} tick {tick}: thrown at {}", b.vel.y);
                        assert!(ground == "slope" || above < fp!(6), "{case} tick {tick}: thrown to {above}");
                    }
                    let b = get(&f, e);
                    // on the slope they tumble on, and a ball may roll off the step to the rim
                    if ground == "slope" || b.pos.x < FP::ONE {
                        continue;
                    }
                    assert!(b.vel.length() < fp!(0.3), "{case}: {:?}", b.vel);
                    if ground == "flat" {
                        assert!(b.pos.y > inner - fp!(0.03), "{case}: rests at {}", b.pos.y);
                    }
                }
            }
        }
    }
}

#[test]
fn a_heavy_fast_body_does_not_press_the_one_under_it_into_the_ground() {
    let set = hulls();
    let ground = flat(33, FP::ONE);
    for (lower_name, lower, inner) in shapes(&set) {
        for (upper_name, upper, _) in shapes(&set) {
            for (speed, mass) in [(18, 8), (32, 8), (80, 8), (160, 64)] {
                let case = format!("{upper_name} on {lower_name} at {speed}, mass {mass}");
                let mut f = frame(&ground, fp!(0.6), FP::ZERO);
                cap(&mut f, speed);
                f.singleton_mut::<PhysicsState>().config.substeps = 16;
                let low = spawn(&mut f, &set, lower, v(fp!(16), fp!(1.1), fp!(16)));
                let high = spawn(&mut f, &set, upper, v(fp!(16.1), fp!(5), fp!(16)));
                let body = f.get_mut::<Body>(high).unwrap();
                body.vel.y = -FP::from_int(speed);
                body.inv_mass = body.inv_mass / FP::from_int(mass);
                body.inv_inertia = body.inv_inertia / FP::from_int(mass);
                let mut scratch = Scratch::with_hulls(set.clone());
                for tick in 0..200 {
                    terrain_step(&mut f, &mut scratch)
                        .unwrap_or_else(|error| panic!("{case} tick {tick}: {error}"));
                    let p = get(&f, low).pos;
                    let over = p.x > FP::ONE && p.x < fp!(31) && p.z > FP::ONE && p.z < fp!(31);
                    assert!(!over || p.y > inner * fp!(0.6), "{case} tick {tick}: {}", p.y);
                }
            }
        }
    }
}

#[test]
fn a_kinematic_body_pressing_down_leaves_the_dynamic_one_on_the_ground() {
    let set = hulls();
    let ground = flat(33, FP::ONE);
    for (name, shape, inner) in shapes(&set) {
        for speed in [1, 8, 80] {
            let case = format!("{name} pressed at {speed}");
            let mut f = frame(&ground, fp!(0.6), FP::ZERO);
            cap(&mut f, speed);
            let e = spawn(&mut f, &set, shape, v(fp!(16), fp!(1.05), fp!(16)));
            let mut scratch = Scratch::with_hulls(set.clone());
            step(&mut f, &mut scratch, 120);
            let rest = get(&f, e).pos.y;
            let plate = Shape::cuboid(fp!(3), FP::HALF, fp!(3));
            let mut press = Body::new_kinematic(v(fp!(16), fp!(4), fp!(16)));
            press.vel.y = -FP::from_int(speed);
            let press = orr_physics3d::spawn_body(&mut f, press, Collider::new(plate).with_filter(1, 3));
            for tick in 0..400 {
                // the plate goes half way into the ground and stays there
                if get(&f, press).pos.y <= rest + fp!(0.2) {
                    f.get_mut::<Body>(press).unwrap().vel = FPVec3::ZERO;
                }
                terrain_step(&mut f, &mut scratch)
                    .unwrap_or_else(|error| panic!("{case} tick {tick}: {error}"));
                // it stays where it lies and the plate overlaps it
                let p = get(&f, e).pos;
                assert!((p.y - rest).abs() < fp!(0.05) && p.y > inner - fp!(0.05), "{case} tick {tick}: {p:?}");
                assert!((p.x - fp!(16)).abs() + (p.z - fp!(16)).abs() < fp!(0.1), "{case} tick {tick}: {p:?}");
            }
        }
    }
}

#[test]
fn rollback_and_replay_across_the_landing_tick_are_bit_exact() {
    let set = hulls();
    let mut f = frame(&flat(33, FP::ONE), fp!(0.6), FP::ZERO);
    cap(&mut f, 160);
    for (i, (_, shape, _)) in shapes(&set).into_iter().enumerate() {
        let x = fp!(8) + FP::from_int(i as i32 * 4);
        let e = spawn(&mut f, &set, shape, v(x, fp!(10), fp!(16)));
        f.get_mut::<Body>(e).unwrap().vel.y = fp!(-160);
        let top = spawn(&mut f, &set, shape, v(x, fp!(14), fp!(16)));
        f.get_mut::<Body>(top).unwrap().vel.y = fp!(-160);
    }
    let start = f.to_bytes();
    let registry = f.registry().clone();
    let mut scratch = Scratch::with_hulls(set.clone());
    let mut expected = Vec::new();
    for _ in 0..40 {
        terrain_step(&mut f, &mut scratch).unwrap();
        expected.push(f.checksum());
    }
    // the scratch that has seen the future and a fresh one must agree
    for mut scratch in [scratch, Scratch::with_hulls(set.clone())] {
        let mut restored = Frame::from_bytes(registry.clone(), &start).unwrap();
        for (tick, &checksum) in expected.iter().enumerate() {
            terrain_step(&mut restored, &mut scratch).unwrap();
            assert_eq!(restored.checksum(), checksum, "tick {tick}");
        }
    }
}

#[test]
fn invalid_input_is_still_refused_whole() {
    let set = hulls();
    for case in 0..3 {
        let mut f = frame(&flat(9, FP::ONE), fp!(0.6), FP::ZERO);
        let e = spawn(&mut f, &set, cube(), v(fp!(4), fp!(2), fp!(4)));
        match case {
            0 => f.get_mut::<Body>(e).unwrap().pos.y = fp!(0.1),
            1 => f.get_mut::<Body>(e).unwrap().vel.y = fp!(-17),
            // a substep this long would outrun the contact query
            _ => {
                cap(&mut f, 160);
                f.singleton_mut::<PhysicsState>().config.substeps = 1;
            }
        }
        let before = f.to_bytes();
        assert!(terrain_step(&mut f, &mut Scratch::new()).is_err(), "case {case}");
        assert_eq!(f.to_bytes(), before);
    }
}

// Corners and edges alone let a peak reach the middle of a thin or tilted body between refreshes.
#[test]
fn spinning_bodies_hit_ridges_and_bumps_without_refusal() {
    let set = hulls();
    let ridge = terrain(33, FP::ONE, |x, _| FP::from_int(16 - (x as i32 - 16).abs()) * fp!(0.8), |_, _| false);
    let bumpy = terrain(33, FP::ONE, |x, z| FP::from_int(((x * 7 + z * 13) % 5) as i32) * fp!(0.3), |_, _| false);
    let thin = Shape::cuboid(FP::ONE, fp!(0.25), FP::HALF);
    let hull = set.shape(0).unwrap();
    for (ground, t, base) in [("ridge", ridge, 16), ("bumpy", bumpy, 4)] {
        for (name, shape) in [("thin", thin), ("box", cube()), ("hull", hull)] {
            for speed in [80, 160] {
                for k in 0..24 {
                    let mut f = frame(&t, fp!(0.6), FP::ZERO);
                    cap(&mut f, speed);
                    let x = fp!(15) + FP::from_int(k) * fp!(0.083);
                    let y = FP::from_int(base + 3) + FP::from_int(k) * fp!(0.0271);
                    let e = spawn(&mut f, &set, shape, v(x, y, fp!(16) + FP::from_int(k % 7) * fp!(0.131)));
                    let body = f.get_mut::<Body>(e).unwrap();
                    if k % 3 != 0 {
                        body.rot = about(v(fp!(0.6), fp!(0.64), fp!(0.48)), k * 29);
                    }
                    body.vel.y = -FP::from_int(speed);
                    body.omega = v(FP::from_int(k % 5 - 2), FP::from_int(k % 3 - 1), FP::from_int(k % 7 - 3)) * fp!(5);
                    let mut scratch = Scratch::with_hulls(set.clone());
                    for tick in 0..90 {
                        terrain_step(&mut f, &mut scratch).unwrap_or_else(|error| {
                            panic!("{ground} {name} {speed} #{k} tick {tick}: {error}")
                        });
                    }
                }
            }
        }
    }
}

#[test]
fn a_kinematic_body_still_pushes_sideways_and_a_pressed_stack_does_not_halt() {
    let ground = flat(33, FP::ONE);
    let set = hulls();
    let mut f = frame(&ground, fp!(0.6), FP::ZERO);
    let e = spawn(&mut f, &set, cube(), v(fp!(16), FP::HALF, fp!(16)));
    let mut paddle = Body::new_kinematic(v(fp!(14), FP::HALF, fp!(16)));
    paddle.vel.x = fp!(2);
    orr_physics3d::spawn_body(&mut f, paddle, Collider::new(cube()).with_filter(1, 3));
    run(&mut f, 120);
    assert!(get(&f, e).pos.x > fp!(18), "{:?}", get(&f, e).pos);

    for speed in [1, 16] {
        let mut f = frame(&ground, fp!(0.6), FP::ZERO);
        let low = spawn(&mut f, &set, cube(), v(fp!(16), FP::HALF, fp!(16)));
        spawn(&mut f, &set, cube(), v(fp!(16), fp!(1.5), fp!(16)));
        let mut press = Body::new_kinematic(v(fp!(16), fp!(4), fp!(16)));
        press.vel.y = -FP::from_int(speed);
        let plate = Shape::cuboid(fp!(3), FP::HALF, fp!(3));
        let press = orr_physics3d::spawn_body(&mut f, press, Collider::new(plate).with_filter(1, 3));
        let mut scratch = Scratch::new();
        for tick in 0..400 {
            if get(&f, press).pos.y <= fp!(1.2) {
                f.get_mut::<Body>(press).unwrap().vel = FPVec3::ZERO;
            }
            terrain_step(&mut f, &mut scratch)
                .unwrap_or_else(|error| panic!("stack at {speed} tick {tick}: {error}"));
            let p = get(&f, low).pos;
            let over = p.x > FP::ONE && p.x < fp!(31) && p.z > FP::ONE && p.z < fp!(31);
            assert!(!over || p.y > fp!(0.3), "stack at {speed} tick {tick}: {p:?}");
        }
    }
}
