//! Heavy bodies on terrain, up to the smallest admitted inverse mass.

mod support;

use orr_ecs::{Entity, Frame};
use orr_fp::{fp, FPVec3, FP};
use orr_physics3d::{Body, Collider, PhysicsState, Scratch, Shape};
use orr_terrain_physics3d::*;
use support::*;

/// A cube with the given inverse mass and the matching inertia.
fn add(f: &mut Frame, x: FP, y: FP, inv_mass: FP, down: i32) -> Entity {
    let shape = cube();
    let mut b = Body::new_dynamic(v(x, y, fp!(16.3)), &shape, FP::ONE);
    b.inv_inertia = b.inv_inertia * inv_mass;
    b.inv_mass = inv_mass;
    b.vel = v(FP::ZERO, FP::from_int(-down), FP::ZERO);
    orr_physics3d::spawn_body(f, b, Collider::new(shape).with_filter(1, 3))
}

fn world() -> Frame {
    frame(&flat(33, FP::ONE), fp!(0.6), FP::ZERO)
}

#[test]
fn a_crate_of_mass_1000_lands_at_the_speed_limit_and_rests() {
    let mut f = world();
    let e = add(&mut f, fp!(16), fp!(1.5), MIN_TERRAIN_INV_MASS, 16);
    run(&mut f, 300);
    let b = get(&f, e);
    assert!((b.pos.y - FP::HALF).abs() < fp!(0.02), "{}", b.pos.y);
    assert_eq!(b.vel, FPVec3::ZERO);
}

#[test]
fn a_crate_of_mass_1000_takes_a_hit_at_twice_the_default_speed_limit() {
    let mut f = world();
    let config = &mut f.singleton_mut::<PhysicsState>().config;
    config.substeps = 16;
    config.max_linear_speed = fp!(32);
    let e = add(&mut f, fp!(16), fp!(2), MIN_TERRAIN_INV_MASS, 32);
    run(&mut f, 300);
    assert!((get(&f, e).pos.y - FP::HALF).abs() < fp!(0.02));
}

#[test]
fn a_heavier_body_is_refused() {
    let mut f = world();
    add(&mut f, fp!(16), fp!(1.5), MIN_TERRAIN_INV_MASS - FP::from_raw(1), 0);
    let before = f.checksum();
    assert!(terrain_step(&mut f, &mut Scratch::new()).is_err());
    assert_eq!(f.checksum(), before);
}

#[test]
fn ten_crates_of_mass_1000_stand_in_a_stack() {
    let mut f = world();
    let stack: Vec<Entity> = (0..10)
        .map(|i| add(&mut f, fp!(16), FP::from_ratio(50 + i * 101, 100), MIN_TERRAIN_INV_MASS, 0))
        .collect();
    run(&mut f, 600);
    for (i, e) in stack.into_iter().enumerate() {
        let want = FP::from_int(i as i32) + FP::HALF;
        assert!((get(&f, e).pos.y - want).abs() < fp!(0.1), "{i}");
    }
}

#[test]
fn the_heaviest_body_hits_the_lightest_with_sixteen_iterations() {
    for substeps in [8, 64] {
        let mut f = world();
        let config = &mut f.singleton_mut::<PhysicsState>().config;
        config.velocity_iterations = 16;
        config.substeps = substeps;
        let light = add(&mut f, fp!(16), FP::HALF, fp!(64), 0);
        let heavy = add(&mut f, fp!(16), fp!(1.5), MIN_TERRAIN_INV_MASS, 16);
        let mut scratch = Scratch::new();
        for tick in 0..600 {
            step(&mut f, &mut scratch, 1);
            // the light cube may be shot off the edge, but never through the ground
            for e in [light, heavy] {
                let p = get(&f, e).pos;
                let over = p.x > FP::ZERO && p.x < fp!(32) && p.z > FP::ZERO && p.z < fp!(32);
                assert!(!over || p.y > fp!(0.25), "{substeps} tick {tick}: {}", p.y);
            }
        }
        let rest = get(&f, heavy);
        assert!((rest.pos.y - FP::HALF).abs() < fp!(0.1), "{substeps}: {}", rest.pos.y);
    }
}

// One velocity iteration cannot stop the heavy body; the light one must still stay on the ground.
#[test]
fn a_heavy_hit_does_not_press_light_bodies_into_the_ground() {
    for (speed, substeps, stack) in [(16, 8, 1), (16, 8, 3), (32, 16, 1), (32, 16, 3)] {
        let mut f = world();
        let config = &mut f.singleton_mut::<PhysicsState>().config;
        config.substeps = substeps;
        config.max_linear_speed = FP::from_int(speed);
        let light: Vec<Entity> = (0..stack)
            .map(|i| add(&mut f, fp!(16), FP::from_int(i) + FP::HALF, FP::ONE, 0))
            .collect();
        let y = FP::from_int(stack) + FP::ONE;
        add(&mut f, fp!(16.1), y, MIN_TERRAIN_INV_MASS, speed);
        let mut scratch = Scratch::new();
        for tick in 0..300 {
            step(&mut f, &mut scratch, 1);
            // a light cube may be shot off the edge, but never into the ground
            for &e in &light {
                let p = get(&f, e).pos;
                let over = p.x > FP::ZERO && p.x < fp!(32) && p.z > FP::ZERO && p.z < fp!(32);
                assert!(!over || p.y > fp!(0.45), "{speed} {stack} tick {tick}: {}", p.y);
            }
        }
    }
}

#[test]
fn a_2_by_2_by_2_crate_of_unit_density_is_admitted() {
    let mut f = world();
    let shape = Shape::cuboid(FP::ONE, FP::ONE, FP::ONE);
    let b = Body::new_dynamic(v(fp!(16), fp!(1.2), fp!(16.3)), &shape, FP::ONE);
    let e = orr_physics3d::spawn_body(&mut f, b, Collider::new(shape).with_filter(1, 3));
    run(&mut f, 120);
    assert!((get(&f, e).pos.y - FP::ONE).abs() < fp!(0.02));
}
