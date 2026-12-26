//! A body that lands fast and deep must not keep the position correction speed.
mod common;

use common::hulls::{sample_hulls, spawn_hull, CUBE};
use common::*;
use orr_ecs::{Entity, Frame};
use orr_fp::{fp, FPQuat, FPVec3, FrameRng, FP};
use orr_physics3d::{
    spawn_body, step, step_with_static_contacts, Body, Collider, HullSet, Scratch, Shape, StaticContact,
    StaticContactObject,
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
                            max_depth: FP::MAX,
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
    for k in 100..=1200 {
        let height = FP::from_ratio(k, 100);
        let rise = drop_on_static(height, fp!(0.8), 200);
        assert_rebound("static", rise, height, fp!(0.4), (fp!(0.96), fp!(1.02)));
    }
}

#[test]
fn a_perfect_bounce_on_static_contacts_keeps_its_height() {
    for height in [1, 2, 3, 6, 12] {
        let height = FP::from_int(height);
        let peaks = static_peaks(height, FP::ONE, 20, 6000);
        let first = peaks[0];
        assert_eq!(peaks.len(), 20, "from {height}");
        assert!((peaks[19] - first).abs() < first * fp!(0.01), "from {height}: {first} then {}", peaks[19]);
        assert!(peaks.iter().all(|&y| y < height * fp!(1.01)), "from {height}: {peaks:?}");
    }
}

/// Speed along the normal after the first bounce off a slope, against `e` times the impact speed.
#[test]
fn restitution_keeps_the_normal_speed_on_static_slopes() {
    for normal in [v3!(0.5, 0.866025, 0), v3!(0.707107, 0.707107, 0)] {
        for height in [1, 3, 6, 12] {
            let mut f = new_frame();
            let floor = static_floor(&mut f, fp!(0.8));
            let e = spawn_sphere(&mut f, FPVec3::new(FP::ZERO, FP::from_int(height), FP::ZERO), fp!(0.4));
            f.get_mut::<Collider>(e).unwrap().friction = FP::ZERO;
            let fall = FP::from_int(height) - fp!(0.4) / normal.y;
            let ideal = fp!(0.8) * (fp!(20) * fall).sqrt() * normal.y;
            let mut sc = Scratch::new();
            let out = (0..200)
                .find_map(|_| {
                    step_on_plane(&mut f, &mut sc, floor, normal);
                    let v = body(&f, e).vel;
                    let out = v.x * normal.x + v.y * normal.y;
                    (out > FP::ZERO).then_some(out)
                })
                .unwrap();
            assert!(out > ideal * fp!(0.98) && out < ideal * fp!(1.02), "from {height}: {out}, ideal {ideal}");
        }
    }
}

#[test]
fn a_flat_box_bounces_on_four_static_points() {
    let half = fp!(0.4);
    for height in [1, 2, 3, 6, 12] {
        let height = FP::from_int(height);
        let mut f = new_frame();
        let floor = static_floor(&mut f, fp!(0.8));
        let e = spawn_box(&mut f, FPVec3::new(FP::ZERO, height, FP::ZERO), FPVec3::splat(half));
        let mut sc = Scratch::new();
        let (mut up, mut rise) = (false, FP::ZERO);
        for _ in 0..200 {
            // the box lands flat, so its four lower corners stay below the center by `half`
            step_with_static_contacts(&mut f, &mut sc, &[floor], &mut |bodies, margin, out| {
                for b in bodies {
                    let separation = b.body.pos.y - half;
                    if separation <= margin {
                        for (id, (x, z)) in [(-1, -1), (1, -1), (1, 1), (-1, 1)].into_iter().enumerate() {
                            out.push(StaticContact {
                                body: b.entity,
                                static_body: floor.entity,
                                point: FPVec3::new(half * FP::from_int(x), FP::ZERO, half * FP::from_int(z)),
                                normal: FPVec3::Y,
                                separation,
                                feature_id: id as u32,
                                max_depth: FP::MAX,
                            });
                        }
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
                rise = rise.max(b.pos.y - half);
            }
        }
        assert_rebound("box", rise, height, half, (fp!(0.98), fp!(1.02)));
    }
}

/// One tick of boxes with half size `half` over a floor that reports every corner as a point.
fn step_box_on_static(f: &mut Frame, sc: &mut Scratch, floor: StaticContactObject, half: FP) {
    step_with_static_contacts(f, sc, &[floor], &mut |bodies, margin, out| {
        for b in bodies {
            for id in 0..8 {
                let side = |axis: u32| if id >> axis & 1 == 1 { half } else { -half };
                let corner = b.body.pos + b.body.rot.rotate_vec3(FPVec3::new(side(0), side(1), side(2)));
                if corner.y <= margin {
                    out.push(StaticContact {
                        body: b.entity,
                        static_body: floor.entity,
                        point: FPVec3::new(corner.x, FP::ZERO, corner.z),
                        normal: FPVec3::Y,
                        separation: corner.y,
                        feature_id: id,
                        max_depth: FP::MAX,
                    });
                }
            }
        }
        Ok::<_, ()>(())
    })
    .unwrap();
}

#[test]
fn a_flat_box_lands_on_static_points_without_spinning_or_sliding() {
    let half = fp!(0.4);
    for height in [1, 2, 3, 6, 9, 12] {
        for restitution in [FP::ZERO, fp!(0.5), fp!(0.8), FP::ONE] {
            for yaw in [FP::ZERO, fp!(0.5)] {
                let label = format!("from {height}, restitution {restitution}, yaw {yaw}");
                let height = FP::from_int(height);
                let mut f = new_frame();
                let floor = static_floor(&mut f, restitution);
                let e = spawn_box(&mut f, FPVec3::new(FP::ZERO, height, FP::ZERO), FPVec3::splat(half));
                f.get_mut::<Body>(e).unwrap().rot = FPQuat::from_axis_angle(FPVec3::Y, yaw);
                let mut sc = Scratch::new();
                let (mut bounces, mut top, mut speed) = (0, FP::ZERO, FP::ZERO);
                for _ in 0..4000 {
                    step_box_on_static(&mut f, &mut sc, floor, half);
                    let b = body(&f, e);
                    for axis in 0..3 {
                        assert!(b.omega.get(axis).abs() < fp!(0.05), "{label}: spins at {:?}", b.omega);
                    }
                    assert!(b.pos.x.abs() < fp!(0.02) && b.pos.z.abs() < fp!(0.02), "{label}: slid to {:?}", b.pos);
                    if speed > FP::ZERO && b.vel.y <= FP::ZERO {
                        bounces += 1;
                        if restitution == FP::ONE {
                            assert!((top - height).abs() < height * fp!(0.01), "{label}: bounce {bounces} reached {top}");
                        }
                        top = FP::ZERO;
                        if bounces == 20 {
                            break;
                        }
                    }
                    top = top.max(b.pos.y);
                    speed = b.vel.y;
                }
                assert!(restitution != FP::ONE || bounces == 20, "{label}: bounced {bounces} times");
            }
        }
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

fn static_floor(f: &mut Frame, restitution: FP) -> StaticContactObject {
    StaticContactObject { entity: f.spawn(), friction: fp!(0.6), restitution, layer: !0, mask: !0 }
}

/// One tick of spheres of radius 0.4 over the plane through the origin with unit `normal`.
fn step_on_plane(f: &mut Frame, sc: &mut Scratch, floor: StaticContactObject, normal: FPVec3) {
    step_with_static_contacts(f, sc, &[floor], &mut |bodies, margin, out| {
        for b in bodies {
            let p = b.body.pos;
            let distance = p.x * normal.x + p.y * normal.y + p.z * normal.z;
            if distance - fp!(0.4) <= margin {
                out.push(StaticContact {
                    body: b.entity,
                    static_body: floor.entity,
                    point: p - FPVec3::new(normal.x * distance, normal.y * distance, normal.z * distance),
                    normal,
                    separation: distance - fp!(0.4),
                    feature_id: 0,
                    max_depth: FP::MAX,
                });
            }
        }
        Ok::<_, ()>(())
    })
    .unwrap();
}

/// Center heights of the first `count` rebounds of a sphere dropped onto a static floor.
fn static_peaks(height: FP, restitution: FP, count: usize, ticks: u32) -> Vec<FP> {
    let mut f = new_frame();
    let floor = static_floor(&mut f, restitution);
    let e = spawn_sphere(&mut f, FPVec3::new(FP::ZERO, height, FP::ZERO), fp!(0.4));
    let mut sc = Scratch::new();
    let (mut peaks, mut up, mut top) = (Vec::new(), false, FP::ZERO);
    for _ in 0..ticks {
        step_on_plane(&mut f, &mut sc, floor, FPVec3::Y);
        let b = body(&f, e);
        if up && b.vel.y <= FP::ZERO {
            peaks.push(top);
            (up, top) = (false, FP::ZERO);
            if peaks.len() == count {
                break;
            }
        }
        if b.vel.y > FP::ZERO {
            (up, top) = (true, top.max(b.pos.y));
        }
    }
    peaks
}

/// [`first_rebound`] for a sphere over a plane given by static contacts.
fn drop_on_static(height: FP, restitution: FP, ticks: u32) -> FP {
    static_peaks(height, restitution, 1, ticks).first().map_or(FP::ZERO, |&y| y - fp!(0.4))
}

/// A dynamic body of mass `mass` over the origin, falling at `speed`.
fn spawn_falling(f: &mut Frame, shape: Shape, y: FP, mass: i32, speed: i32) -> Entity {
    let mut b = Body::new_dynamic(FPVec3::new(FP::ZERO, y, FP::ZERO), &shape, FP::from_int(mass));
    b.vel.y = -FP::from_int(speed);
    spawn_body(f, b, Collider::new(shape).with_friction(fp!(0.6)))
}

/// How deep a unit box or a ball of radius 0.5 at `top` is inside a unit box at `low`, both unrotated.
fn overlap(shape: Shape, low: FPVec3, top: FPVec3) -> FP {
    let d = top - low;
    let d = FPVec3::new(d.x.abs(), d.y.abs(), d.z.abs());
    if shape.kind == Shape::sphere(FP::HALF).kind {
        let out = |x: FP| (x - FP::HALF).max(FP::ZERO);
        (FP::HALF - FPVec3::new(out(d.x), out(d.y), out(d.z)).length()).max(FP::ZERO)
    } else {
        (FP::ONE - d.x).min(FP::ONE - d.y).min(FP::ONE - d.z).max(FP::ZERO)
    }
}

/// What a hit on stacked boxes does: the largest upward speed of any body, the deepest overlap of
/// the falling body with the top box and of the bottom box with the floor over the whole run and
/// at its end, and whether the boxes stay stacked.
struct Hit {
    up: FP,
    depth: FP,
    end_depth: FP,
    stacked: bool,
}

/// A body of `mass` hits `count` stacked unit boxes of mass 1 at `speed`.
fn drop_on_boxes(shape: Shape, count: i32, mass: i32, speed: i32, gap: FP) -> Hit {
    let cube = Shape::cuboid(FP::HALF, FP::HALF, FP::HALF);
    let mut f = new_frame();
    ground(&mut f);
    let boxes: Vec<Entity> =
        (0..count).map(|i| spawn_falling(&mut f, cube, FP::HALF + FP::from_int(i), 1, 0)).collect();
    let mut sc = Scratch::new();
    run(&mut f, &mut sc, 60);
    let surface = body(&f, boxes[boxes.len() - 1]).pos.y + FP::HALF;
    let top = spawn_falling(&mut f, shape, surface + FP::HALF + gap, mass, speed);
    let (mut up, mut depth, mut end_depth) = (FP::ZERO, FP::ZERO, FP::ZERO);
    for _ in 0..120 {
        step(&mut f, &mut sc);
        for &e in boxes.iter().chain([&top]) {
            up = up.max(body(&f, e).vel.y);
        }
        let floor = FP::HALF - body(&f, boxes[0]).pos.y;
        end_depth = overlap(shape, body(&f, boxes[boxes.len() - 1]).pos, body(&f, top).pos).max(floor);
        depth = depth.max(end_depth);
    }
    let stacked = boxes.iter().enumerate().all(|(i, &e)| (body(&f, e).pos.y - FP::HALF - FP::from_int(i as i32)).abs() < fp!(0.05));
    Hit { up, depth, end_depth, stacked }
}

#[test]
fn a_hit_on_a_resting_box_does_not_throw_it_up() {
    let cube = Shape::cuboid(FP::HALF, FP::HALF, FP::HALF);
    for (shape, limit) in [(cube, fp!(1.4)), (Shape::sphere(FP::HALF), fp!(0.6))] {
        for mass in [1, 4, 16] {
            for speed in [4, 8, 16] {
                for gap in [fp!(0.05), fp!(0.15)] {
                    let hit = drop_on_boxes(shape, 1, mass, speed, gap);
                    let case = format!("kind {} mass {mass} speed {speed} gap {gap}", shape.kind);
                    assert!(hit.up < limit, "{case}: up {}", hit.up);
                    // the contact is first seen up to one tick of travel deep
                    assert!(hit.depth < fp!(0.35), "{case}: depth {}", hit.depth);
                    assert!(hit.end_depth < fp!(0.02), "{case}: still {} deep", hit.end_depth);
                }
            }
        }
    }
}

#[test]
fn a_hit_of_sixteen_times_the_mass_or_more_stays_on_the_box() {
    let cube = Shape::cuboid(FP::HALF, FP::HALF, FP::HALF);
    for mass in [16, 64] {
        for speed in [4, 8, 16] {
            for gap in [fp!(0.05), fp!(0.15)] {
                let hit = drop_on_boxes(cube, 1, mass, speed, gap);
                assert!(hit.up < fp!(1.5) && hit.stacked, "mass {mass} speed {speed} gap {gap}: up {}, stacked {}", hit.up, hit.stacked);
                assert!(hit.depth < fp!(0.5), "mass {mass} speed {speed} gap {gap}: depth {}", hit.depth);
            }
        }
    }
}

#[test]
fn a_heavy_hit_leaves_a_stack_of_three_standing() {
    let cube = Shape::cuboid(FP::HALF, FP::HALF, FP::HALF);
    let hit = drop_on_boxes(cube, 3, 4, 8, fp!(0.05));
    assert!(hit.up < FP::ONE && hit.stacked, "up {}, stacked {}", hit.up, hit.stacked);
    assert!(hit.depth < fp!(0.2) && hit.end_depth < fp!(0.02), "depth {}, end {}", hit.depth, hit.end_depth);
}
