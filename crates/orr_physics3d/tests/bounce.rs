//! A body that lands fast and deep must not keep the position correction speed.
mod common;

use common::hulls::{sample_hulls, spawn_hull, CUBE};
use common::*;
use orr_ecs::{Entity, Frame};
use orr_fp::{fp, FPQuat, FPVec3, FrameRng, FP};
use orr_physics3d::{
    step, step_with_static_contacts, Body, Collider, HullSet, Scratch, StaticContact, StaticContactObject,
};

const SHAPES: [&str; 4] = ["sphere", "box", "capsule", "hull"];

/// A body of `shape` at `height` and the height its center rests at.
fn spawn_dropped(f: &mut Frame, hulls: &HullSet, shape: &str, height: FP, restitution: FP) -> (Entity, FP) {
    let p = FPVec3::new(FP::ZERO, height, FP::ZERO);
    let (e, rest) = match shape {
        "sphere" => (spawn_sphere(f, p, fp!(0.4)), fp!(0.4)),
        "box" => (spawn_box(f, p, v3!(0.4, 0.4, 0.4)), fp!(0.4)),
        "capsule" => (spawn_capsule(f, p, fp!(0.3), fp!(0.2), FPQuat::IDENTITY), fp!(0.5)),
        _ => (spawn_hull(f, hulls, CUBE, p, FPQuat::IDENTITY), fp!(0.5)),
    };
    f.get_mut::<Collider>(e).unwrap().restitution = restitution;
    (e, rest)
}

/// Highest point above the rest height after the first landing, and the lowest
/// final height, of a body dropped from `height` onto the floor.
fn drop_on_ground(shape: &str, height: FP, restitution: FP, ticks: u32) -> (FP, FP) {
    let hulls = sample_hulls();
    let mut f = new_frame();
    ground(&mut f);
    let (e, rest) = spawn_dropped(&mut f, &hulls, shape, height, restitution);
    let mut sc = Scratch::with_hulls(hulls);
    let (mut landed, mut rise) = (false, FP::ZERO);
    for _ in 0..ticks {
        step(&mut f, &mut sc);
        let y = body(&f, e).pos.y;
        landed |= y < rest + fp!(0.03);
        if landed {
            rise = rise.max(y - rest);
        }
    }
    assert!(landed, "{shape} never landed");
    (rise, body(&f, e).pos.y - rest)
}

#[test]
fn a_fast_landing_without_restitution_does_not_bounce() {
    for shape in SHAPES {
        for height in [fp!(2), fp!(6), fp!(12)] {
            let (rise, rest) = drop_on_ground(shape, height, FP::ZERO, 300);
            assert!(rise < fp!(0.04), "{shape} from {height} rose {rise}");
            assert!(rest.abs() < fp!(0.02), "{shape} from {height} rests at {rest}");
        }
    }
}

#[test]
fn restitution_reaches_the_ideal_height() {
    for height in [fp!(1), fp!(2.5), fp!(6)] {
        let ideal = fp!(0.64) * (height - fp!(0.4));
        let (rise, _) = drop_on_ground("sphere", height, fp!(0.8), 200);
        assert!((rise - ideal).abs() < fp!(0.02), "from {height}: {rise}, ideal {ideal}");
    }
}

#[test]
fn an_overlap_at_spawn_separates_without_a_launch() {
    for y in [fp!(0.3), fp!(0), fp!(-0.2)] {
        let mut f = new_frame();
        ground(&mut f);
        let e = spawn_sphere(&mut f, FPVec3::new(FP::ZERO, y, FP::ZERO), fp!(0.4));
        let mut sc = Scratch::new();
        for _ in 0..240 {
            step(&mut f, &mut sc);
            assert!(body(&f, e).pos.y < fp!(0.42), "launched from {y}");
        }
        assert!(body(&f, e).pos.y > fp!(0.38), "did not separate from {y}");
    }
}

#[test]
fn a_fast_landing_on_static_contacts_does_not_bounce() {
    for height in [fp!(2), fp!(6), fp!(12)] {
        let mut f = new_frame();
        let entity = f.spawn();
        let floor = StaticContactObject { entity, friction: fp!(0.6), restitution: FP::ZERO, layer: !0, mask: !0 };
        let e = spawn_sphere(&mut f, FPVec3::new(FP::ZERO, height, FP::ZERO), fp!(0.4));
        let mut sc = Scratch::new();
        let mut landed = false;
        for _ in 0..300 {
            step_with_static_contacts(&mut f, &mut sc, &[floor], &mut |bodies, margin, out| {
                for b in bodies {
                    let separation = b.body.pos.y - fp!(0.4);
                    if separation <= margin {
                        out.push(StaticContact {
                            body: b.entity,
                            static_body: floor.entity,
                            point: FPVec3::new(b.body.pos.x, FP::ZERO, b.body.pos.z),
                            normal: FPVec3::Y,
                            separation,
                            feature_id: 0,
                        });
                    }
                }
                Ok::<_, ()>(())
            })
            .unwrap();
            let y = body(&f, e).pos.y;
            landed |= y < fp!(0.43);
            assert!(!landed || y < fp!(0.44), "from {height} rose to {y}");
        }
        assert!(landed);
    }
}

/// The first rebound of restitution 0.8 relative to `0.64 * fall height` lies in `(low, high)`.
fn assert_rebound(label: &str, rise: FP, height: FP, rest: FP, (low, high): (FP, FP)) {
    let ideal = fp!(0.64) * (height - rest);
    assert!(rise > ideal * low && rise < ideal * high, "{label} from {height} rose {rise}, ideal {ideal}");
}

/// Highest point above the rest height of the first rebound of a body dropped onto the floor.
fn first_rebound(shape: &str, height: FP) -> FP {
    let hulls = sample_hulls();
    let mut f = new_frame();
    ground(&mut f);
    let (e, rest) = spawn_dropped(&mut f, &hulls, shape, height, fp!(0.8));
    let mut sc = Scratch::with_hulls(hulls);
    let (mut up, mut rise) = (false, FP::ZERO);
    for _ in 0..200 {
        step(&mut f, &mut sc);
        let b = body(&f, e);
        if up && b.vel.y <= FP::ZERO {
            break;
        }
        up |= b.vel.y > FP::ZERO;
        if up {
            rise = rise.max(b.pos.y - rest);
        }
    }
    rise
}

#[test]
fn restitution_bounces_from_every_height() {
    for k in 100..=1200 {
        let height = FP::from_ratio(k, 100);
        assert_rebound("sphere", first_rebound("sphere", height), height, fp!(0.4), (fp!(0.96), fp!(1.02)));
    }
    for (shape, rest) in [("box", fp!(0.4)), ("capsule", fp!(0.5)), ("hull", fp!(0.5))] {
        for height in [fp!(1), fp!(1.5), fp!(2), fp!(3), fp!(6), fp!(12)] {
            assert_rebound(shape, first_rebound(shape, height), height, rest, (fp!(0.97), fp!(1.03)));
        }
    }
}

#[test]
fn restitution_bounces_from_every_height_on_static_contacts() {
    // A static contact appears mid tick, so up to one tick of gravity is missing from the speed.
    for k in 100..=1200 {
        let height = FP::from_ratio(k, 100);
        let rise = drop_on_static(height, fp!(0.8), 200);
        assert_rebound("static", rise, height, fp!(0.4), (fp!(0.9), fp!(1)));
    }
}

#[test]
fn a_perfect_bounce_does_not_gain_height() {
    for shape in SHAPES {
        for height in [1, 3, 12] {
            let height = FP::from_int(height);
            let hulls = sample_hulls();
            let mut f = new_frame();
            ground(&mut f);
            let (e, _) = spawn_dropped(&mut f, &hulls, shape, height, FP::ONE);
            let mut sc = Scratch::with_hulls(hulls);
            let (mut bounces, mut speed) = (0, FP::ZERO);
            for _ in 0..3000 {
                step(&mut f, &mut sc);
                let b = body(&f, e);
                if speed > FP::ZERO && b.vel.y <= FP::ZERO {
                    bounces += 1;
                    assert!(b.pos.y < height * fp!(1.03), "{shape} from {height} reached {}", b.pos.y);
                }
                speed = b.vel.y;
            }
            assert!(bounces >= 10, "{shape} from {height} bounced {bounces} times");
        }
    }
}

#[test]
fn a_bouncy_pile_does_not_throw_bodies() {
    for seed in 0..4 {
        let hulls = sample_hulls();
        let mut f = new_frame();
        ground(&mut f);
        let mut rng = FrameRng::new(1000 + seed);
        let bodies: Vec<Entity> = (0..24)
            .map(|i| {
                let (e, _) = spawn_dropped(&mut f, &hulls, SHAPES[i % 4], fp!(1), fp!(0.8));
                let mut side = || rng.range_fp(fp!(-1.5), fp!(1.5));
                let (x, z) = (side(), side());
                f.get_mut::<Body>(e).unwrap().pos = FPVec3::new(x, rng.range_fp(fp!(0.4), fp!(4)), z);
                e
            })
            .collect();
        let mut sc = Scratch::with_hulls(hulls);
        let mut top = FP::ZERO;
        for _ in 0..600 {
            step(&mut f, &mut sc);
            for &e in &bodies {
                top = top.max(body(&f, e).pos.y);
                assert!(body(&f, e).pos.y > FP::ZERO, "seed {seed}: under the floor");
            }
        }
        assert!(top < fp!(8), "seed {seed}: thrown to {top}");
    }
}

/// [`first_rebound`] for a sphere over a plane given by static contacts.
fn drop_on_static(height: FP, restitution: FP, ticks: u32) -> FP {
    let mut f = new_frame();
    let entity = f.spawn();
    let floor = StaticContactObject { entity, friction: fp!(0.6), restitution, layer: !0, mask: !0 };
    let e = spawn_sphere(&mut f, FPVec3::new(FP::ZERO, height, FP::ZERO), fp!(0.4));
    let mut sc = Scratch::new();
    let (mut up, mut rise) = (false, FP::ZERO);
    for _ in 0..ticks {
        step_with_static_contacts(&mut f, &mut sc, &[floor], &mut |bodies, margin, out| {
            for b in bodies {
                let separation = b.body.pos.y - fp!(0.4);
                if separation <= margin {
                    out.push(StaticContact {
                        body: b.entity,
                        static_body: floor.entity,
                        point: FPVec3::new(b.body.pos.x, FP::ZERO, b.body.pos.z),
                        normal: FPVec3::Y,
                        separation,
                        feature_id: 0,
                    });
                }
            }
            Ok::<_, ()>(())
        })
        .unwrap();
        let b = body(&f, e);
        if up && b.vel.y <= FP::ZERO {
            break;
        }
        up |= b.vel.y > FP::ZERO;
        if up {
            rise = rise.max(b.pos.y - fp!(0.4));
        }
    }
    rise
}
