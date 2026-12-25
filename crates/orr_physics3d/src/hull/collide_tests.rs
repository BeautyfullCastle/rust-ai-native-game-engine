//! The pruned axis searches of [`super`] against plain ones.

use orr_fp::{FPQuat, FrameRng};

use super::*;
use crate::fastmath::{sqrt, vdiv};
use crate::geom::dotr;
use crate::hull::edge_axis::{edge_axis, EdgeAxis};
use crate::hull::Hull;

fn plain_face_axis(of: &Polytope, points: &[FPVec3], margin: FP) -> Option<(FP, usize)> {
    let mut best = (FP::MIN, 0);
    for (i, face) in of.faces.iter().enumerate() {
        let separation = Polytope::clearance(face, points);
        if separation > best.0 {
            best = (separation, i);
        }
    }
    (best.0 <= margin).then_some(best)
}

/// Edge pairs with a smaller squared sine are parallel.
const PARALLEL: FP = fp!(0.0025);

/// Every edge pair, each with its own Gauss map test.
fn plain_edge_axis(a: &Polytope, b: &Polytope, margin: FP) -> Result<Option<EdgeAxis>, ()> {
    let mut best: Option<EdgeAxis> = None;
    for (i, edge_a) in a.edges.iter().enumerate() {
        let on_a = a.vertices[usize::from(edge_a.v0)];
        for (j, edge_b) in b.edges.iter().enumerate() {
            let sign = |shape: &Polytope, face: u8, along: FPVec3| dotr(shape.faces[usize::from(face)].normal, along).signum();
            let (cba, dba) = (-sign(b, edge_b.face0, edge_a.direction), -sign(b, edge_b.face1, edge_a.direction));
            let (adc, bdc) = (sign(a, edge_a.face0, edge_b.direction), sign(a, edge_a.face1, edge_b.direction));
            let cross = edge_a.direction.cross(edge_b.direction);
            let square = cross.length_sq();
            if !(cba * dba < 0 && adc * bdc < 0 && cba * bdc > 0) || square < PARALLEL {
                continue;
            }
            let mut normal = vdiv(cross, sqrt(square));
            if normal.dot(on_a) < FP::ZERO {
                normal = -normal;
            }
            let separation = normal.dot(b.vertices[usize::from(edge_b.v0)] - on_a);
            if separation > margin {
                return Err(());
            }
            if best.is_none_or(|axis| separation > axis.separation) {
                best = Some(EdgeAxis { separation, normal, first: i, second: j });
            }
        }
    }
    Ok(best)
}

fn cloud(seed: u64, count: usize, round: bool) -> Hull {
    let mut rng = FrameRng::new(seed);
    let mut part = || rng.range_fp(-FP::ONE, FP::ONE);
    let points: Vec<FPVec3> = (0..count)
        .map(|_| FPVec3::new(part(), part(), part()))
        .map(|point| if round { point.normalize_or_zero() * FP::HALF } else { point * FP::HALF })
        .collect();
    Hull::from_points(&points).expect("test hull")
}

#[test]
fn pruned_axes_match_the_plain_search() {
    let hulls = [cloud(3, 8, false), cloud(5, 12, false), cloud(7, 24, false), cloud(11, 34, true)];
    let cube = BoxPolytope::new(FPVec3::new(FP::HALF, FP::HALF, FP::HALF));
    let shapes: Vec<Polytope> = hulls.iter().map(Hull::view).chain([cube.view()]).collect();
    let mut rng = FrameRng::new(42);
    let (mut touching, mut apart) = (0, 0);
    for case in 0..4000 {
        let a = shapes[case % shapes.len()];
        let b = shapes[case / shapes.len() % shapes.len()];
        let mut part = |reach: FP| rng.range_fp(-reach, reach);
        // Every eighth case keeps the second shape square to the first, so faces and edges line up.
        let turn = if case % 8 == 0 {
            FPQuat::IDENTITY
        } else {
            FPQuat::from_axis_angle(FPVec3::new(part(FP::ONE), part(FP::ONE), part(FP::ONE)).normalize_or_zero(), part(fp!(3)))
        };
        let offset = FPVec3::new(part(fp!(1.2)), part(fp!(1.2)), part(fp!(1.2)));
        let mut placed = Placed::new(&b, turn.to_mat3(), offset);
        placed.place_faces_and_edges(&b);
        let placed = placed.view(&b);
        let margin = fp!(0.02);

        let face_a = plain_face_axis(&a, placed.vertices, margin);
        assert_eq!(face_axis(&a, placed.vertices, margin, FP::MIN), face_a, "case {case}");
        if let Some((separation, _)) = face_a {
            let floor = (separation + PREFERENCE).min(margin);
            let expected = plain_face_axis(&placed, a.vertices, margin).map(|best| if best.0 > floor { best } else { (floor, 0) });
            assert_eq!(face_axis(&placed, a.vertices, margin, floor), expected, "case {case}");
        }

        let key = |axis: Result<Option<EdgeAxis>, ()>| axis.map(|best| best.map(|e| (e.separation, e.normal, e.first, e.second)));
        let edge = key(edge_axis(&a, &placed, margin));
        assert_eq!(edge, key(plain_edge_axis(&a, &placed, margin)), "case {case}");
        match edge {
            Ok(Some(_)) => touching += 1,
            _ => apart += 1,
        }
    }
    assert!(touching > 500 && apart > 500, "{touching} with an edge axis, {apart} without");
}
