//! Point sets and hull scenes shared by the hull tests.

use std::sync::Arc;

use orr_ecs::{Entity, Frame};
use orr_fp::{fp, FPQuat, FPVec3, FrameRng, FP};
use orr_physics3d::{spawn_body, step, Body, Collider, Hull, HullSet, Scratch};

/// Indices into [`sample_hulls`].
pub const CUBE: u32 = 0;
pub const TETRAHEDRON: u32 = 1;
pub const WEDGE: u32 = 2;
pub const ROCK: u32 = 3;

pub fn box_points(half: FPVec3) -> Vec<FPVec3> {
    (0..8)
        .map(|i| {
            let part = |bit: i32, value: FP| if i & bit != 0 { value } else { -value };
            FPVec3::new(part(1, half.x), part(2, half.y), part(4, half.z))
        })
        .collect()
}

pub fn tetrahedron_points() -> Vec<FPVec3> {
    vec![v3!(0.6, 0.6, 0.6), v3!(0.6, -0.6, -0.6), v3!(-0.6, 0.6, -0.6), v3!(-0.6, -0.6, 0.6)]
}

pub fn wedge_points() -> Vec<FPVec3> {
    let mut points = vec![];
    for z in [fp!(-0.5), fp!(0.5)] {
        for (x, y) in [(fp!(-0.8), fp!(-0.4)), (fp!(0.8), fp!(-0.4)), (fp!(-0.8), fp!(0.4))] {
            points.push(FPVec3::new(x, y, z));
        }
    }
    points
}

pub fn random_points(seed: u64, count: usize, reach: FP) -> Vec<FPVec3> {
    let mut rng = FrameRng::new(seed);
    let mut part = || rng.range_fp(-reach, reach);
    (0..count).map(|_| FPVec3::new(part(), part(), part())).collect()
}

/// A cube of side 1, a tetrahedron, a wedge and an irregular rock.
pub fn sample_hulls() -> Arc<HullSet> {
    let build = |points: &[FPVec3]| Hull::from_points(points).expect("sample hull");
    Arc::new(HullSet::new(vec![
        build(&box_points(v3!(0.5, 0.5, 0.5))),
        build(&tetrahedron_points()),
        build(&wedge_points()),
        build(&random_points(7, 24, fp!(0.5))),
    ]))
}

pub fn spawn_hull(f: &mut Frame, hulls: &HullSet, index: u32, pos: FPVec3, rot: FPQuat) -> Entity {
    let body = hulls.body(pos, index, FP::ONE).expect("hull index").with_rotation(rot);
    let shape = hulls.shape(index).expect("hull index");
    spawn_body(f, body, Collider::new(shape).with_friction(fp!(0.6)))
}

/// Hulls, boxes, spheres and capsules dropped into a small walled floor.
pub fn hull_pile(hulls: &HullSet, count: i32) -> Frame {
    let mut f = super::new_frame();
    super::ground(&mut f);
    for (x, z) in [(3, 0), (-3, 0), (0, 3), (0, -3)] {
        let half = if x != 0 { v3!(0.5, 2, 3.5) } else { v3!(3.5, 2, 0.5) };
        let pos = FPVec3::new(FP::from_int(x), fp!(2), FP::from_int(z));
        spawn_body(&mut f, Body::new_static(pos), Collider::new(orr_physics3d::Shape::cuboid(half.x, half.y, half.z)));
    }
    let mut rng = FrameRng::new(5);
    for i in 0..count {
        let x = FP::from_int(i % 3 - 1) * fp!(1.3) + rng.range_fp(fp!(-0.1), fp!(0.1));
        let z = FP::from_int((i / 3) % 3 - 1) * fp!(1.3) + rng.range_fp(fp!(-0.1), fp!(0.1));
        let pos = FPVec3::new(x, fp!(1) + FP::from_int(i / 9) * fp!(1.4), z);
        let axis = v3!(1, 2, 0.5).normalize_or_zero();
        let rot = FPQuat::from_axis_angle(axis, rng.range_fp(fp!(-3), fp!(3)));
        match i % 7 {
            4 => {
                super::spawn_box(&mut f, pos, v3!(0.35, 0.3, 0.4));
            }
            5 => {
                super::spawn_sphere(&mut f, pos, fp!(0.4));
            }
            6 => {
                super::spawn_capsule(&mut f, pos, fp!(0.3), fp!(0.25), rot);
            }
            kind => {
                spawn_hull(&mut f, hulls, kind as u32, pos, rot);
            }
        }
    }
    f
}

pub fn run_hulls(f: &mut Frame, hulls: &Arc<HullSet>, ticks: u32) {
    let mut scratch = Scratch::with_hulls(hulls.clone());
    for _ in 0..ticks {
        step(f, &mut scratch);
    }
}

/// A round hull of 34 points, 62 faces: just under the face limit.
pub fn round_hulls() -> Arc<HullSet> {
    let points: Vec<FPVec3> = random_points(11, 34, FP::ONE).iter().map(|p| p.normalize_or_zero() * fp!(0.5)).collect();
    let hull = Hull::from_points(&points).expect("round hull");
    assert!(hull.face_count() >= 60, "the bench measures a hull near the face limit");
    Arc::new(HullSet::new(vec![hull]))
}

/// The arena of `scenes::bench_pile` filled with the hulls of the set. With
/// `mixed`, every other body is a sphere, a box or a capsule.
pub fn bench_hull_pile(hulls: &HullSet, count: i32, sleeping: bool, mixed: bool) -> Frame {
    let (mut f, side, cell) = super::scenes::bench_arena(count, sleeping);
    let kinds = (0u32..).take_while(|&index| hulls.get(index).is_some()).count() as i32;
    let mut rng = FrameRng::new(99);
    for i in 0..count {
        let (cx, cz, layer) = (i % side, (i / side) % side, i / (side * side));
        let x = (FP::from_int(cx) - FP::from_int(side - 1) * FP::HALF) * cell + rng.range_fp(fp!(-0.1), fp!(0.1));
        let z = (FP::from_int(cz) - FP::from_int(side - 1) * FP::HALF) * cell + rng.range_fp(fp!(-0.1), fp!(0.1));
        let pos = FPVec3::new(x, fp!(0.7) + FP::from_int(layer) * fp!(1.2), z);
        let axis = v3!(1, 2, 0.5).normalize_or_zero();
        let rot = FPQuat::from_axis_angle(axis, rng.range_fp(fp!(-3), fp!(3)));
        match (mixed && i % 2 == 1, i / 2 % 3) {
            (true, 0) => {
                super::spawn_sphere(&mut f, pos, fp!(0.4));
            }
            (true, 1) => {
                super::spawn_box(&mut f, pos, v3!(0.35, 0.35, 0.35));
            }
            (true, _) => {
                super::spawn_capsule(&mut f, pos, fp!(0.3), fp!(0.25), rot);
            }
            (false, _) => {
                spawn_hull(&mut f, hulls, (i % kinds) as u32, pos, rot);
            }
        }
    }
    f
}
