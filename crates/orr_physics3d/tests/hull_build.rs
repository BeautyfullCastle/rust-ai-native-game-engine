//! Building hulls from points: faces, mass, determinism and rejected input.
#![deny(clippy::float_arithmetic)]
mod common;

use common::hulls::*;
use orr_fp::{fp, FPQuat, FPVec3, FP};
use orr_physics3d::{Hull, HullError, HullSet, Shape, MAX_HULL_INPUT_POINTS};

fn close(a: FP, b: FP, tolerance: FP) -> bool {
    (a - b).abs() <= tolerance
}

/// Every input point, moved into the hull frame, is behind every face.
fn contains_all(hull: &Hull, points: &[FPVec3]) {
    for &point in points {
        let local = hull.orientation().conjugate().rotate_vec3(point - hull.origin());
        for face in 0..hull.face_count() {
            let (normal, indices) = hull.face(face).unwrap();
            let outside = normal.dot(local - hull.vertices()[usize::from(indices[0])]);
            assert!(outside <= fp!(0.005), "point {point:?} is {outside} outside face {face}");
        }
    }
}

#[test]
fn cube_has_six_quads_and_box_mass() {
    let hull = Hull::from_points(&box_points(v3!(0.5, 0.5, 0.5))).unwrap();
    assert_eq!((hull.vertices().len(), hull.face_count()), (8, 6));
    assert!((0..6).all(|face| hull.face(face).unwrap().1.len() == 4));
    assert_eq!(hull.half_extents(), v3!(0.5, 0.5, 0.5));
    assert_eq!((hull.origin(), hull.orientation()), (FPVec3::ZERO, FPQuat::IDENTITY));
    let (mass, solid_box) = (hull.mass_data(FP::ONE), Shape::cuboid(FP::HALF, FP::HALF, FP::HALF).mass_data(FP::ONE));
    assert_eq!(mass.mass, solid_box.mass);
    assert!(close(mass.inertia.x, solid_box.inertia.x, FP::from_raw(2)), "{mass:?} {solid_box:?}");
}

#[test]
fn tetrahedron_and_wedge_have_their_faces_and_volumes() {
    let tetrahedron = Hull::from_points(&tetrahedron_points()).unwrap();
    assert_eq!((tetrahedron.vertices().len(), tetrahedron.face_count()), (4, 4));
    // Volume of a regular tetrahedron in a cube of side 1.2 is a third of the cube.
    assert!(close(tetrahedron.volume(), fp!(0.576), fp!(0.001)), "{}", tetrahedron.volume());

    let wedge = Hull::from_points(&wedge_points()).unwrap();
    assert_eq!((wedge.vertices().len(), wedge.face_count()), (6, 5));
    assert!(close(wedge.volume(), fp!(0.64), fp!(0.001)), "{}", wedge.volume());
    let third = v3!(-0.266667, -0.133333, 0);
    assert!((wedge.origin() - third).length() < fp!(0.001), "{:?}", wedge.origin());
    contains_all(&wedge, &wedge_points());
}

#[test]
fn rotated_box_is_turned_back_to_principal_axes() {
    let turn = FPQuat::from_axis_angle(v3!(1, 2, 3).normalize_or_zero(), fp!(0.7));
    let shift = v3!(4, -2, 1);
    let points: Vec<FPVec3> =
        box_points(v3!(1, 0.5, 0.25)).iter().map(|&p| turn.rotate_vec3(p) + shift).collect();
    let hull = Hull::from_points(&points).unwrap();
    assert_eq!((hull.vertices().len(), hull.face_count()), (8, 6), "rounded corners keep quads");
    assert!((hull.origin() - shift).length() < fp!(0.001));
    let mut half = [hull.half_extents().x, hull.half_extents().y, hull.half_extents().z];
    half.sort();
    assert!(half.iter().zip([fp!(0.25), fp!(0.5), fp!(1)]).all(|(&a, b)| close(a, b, fp!(0.002))), "{half:?}");
    let expected = Shape::cuboid(fp!(1), fp!(0.5), fp!(0.25)).mass_data(FP::ONE);
    let mass = hull.mass_data(FP::ONE);
    let sum = |v: FPVec3| v.x + v.y + v.z;
    assert!(close(sum(mass.inertia), sum(expected.inertia), fp!(0.005)), "{mass:?} {expected:?}");
    contains_all(&hull, &points);
    let (moved, tilted) = (v3!(10, 0, -3), FPQuat::from_axis_angle(FPVec3::X, fp!(1.2)));
    let (position, rotation) = hull.placement(moved, tilted);
    for &vertex in hull.vertices() {
        let world = position + rotation.rotate_vec3(vertex);
        let expected = |p: FPVec3| moved + tilted.rotate_vec3(p);
        assert!(points.iter().any(|&p| (expected(p) - world).length() < fp!(0.003)), "{world:?}");
    }
}

#[test]
fn random_points_are_contained_and_order_does_not_matter() {
    for seed in 0..40 {
        let points = random_points(seed, 30, fp!(3));
        let hull = Hull::from_points(&points).unwrap_or_else(|error| panic!("seed {seed}: {error}"));
        contains_all(&hull, &points);
        let mut shuffled: Vec<FPVec3> = points.iter().rev().copied().collect();
        shuffled.extend_from_slice(&points[..7]);
        assert_eq!(Hull::from_points(&shuffled).unwrap(), hull, "seed {seed}");
    }
}

#[test]
fn interior_face_and_edge_points_are_not_vertices() {
    let mut points = box_points(v3!(1, 1, 1));
    points.extend([v3!(0, 0, 0), v3!(1, 0, 0), v3!(1, 1, 0), v3!(0.5, -1, 0.5), v3!(1, 1, 1)]);
    let hull = Hull::from_points(&points).unwrap();
    assert_eq!((hull.vertices().len(), hull.face_count()), (8, 6));
}

/// Every edge joins two faces and Euler's formula holds.
fn is_closed(hull: &Hull) -> bool {
    let mut edges = vec![];
    for face in 0..hull.face_count() {
        let indices = hull.face(face).unwrap().1;
        for i in 0..indices.len() {
            edges.push((indices[i], indices[(i + 1) % indices.len()]));
        }
    }
    let twins = edges.iter().all(|&(a, b)| edges.iter().filter(|&&edge| edge == (b, a)).count() == 1);
    twins && hull.vertices().len() + hull.face_count() == edges.len() / 2 + 2
}

#[test]
fn coplanar_heavy_and_noisy_clouds_stay_closed() {
    let mut rng = orr_fp::FrameRng::new(21);
    let mut built = 0;
    for round in 0..3000 {
        // Lattice points are full of coplanar and collinear sets; the noise
        // of a few raw units makes slivers.
        let noise = [0, 3, 90][round % 3];
        let mut part = || FP::from_raw(i64::from(rng.range_i32(-2, 3)) * 20_000 + i64::from(rng.range_i32(-noise, noise + 1)));
        let points: Vec<FPVec3> = (0..6 + round % 20).map(|_| FPVec3::new(part(), part(), part())).collect();
        match Hull::from_points(&points) {
            Ok(hull) => {
                built += 1;
                assert!(is_closed(&hull), "round {round}");
                contains_all(&hull, &points);
            }
            Err(error) => assert!(matches!(error, HullError::Degenerate | HullError::TooThin), "round {round}: {error}"),
        }
    }
    assert!(built > 2500, "{built}");
}

#[test]
fn bad_input_is_rejected() {
    let error = |points: &[FPVec3]| Hull::from_points(points).unwrap_err();
    let cube = box_points(v3!(1, 1, 1));
    assert_eq!(error(&cube[..3]), HullError::TooFewPoints);
    assert_eq!(error(&vec![FPVec3::ZERO; MAX_HULL_INPUT_POINTS + 1]), HullError::TooManyPoints);
    assert_eq!(error(&[FPVec3::ONE; 9]), HullError::Degenerate);
    let line: Vec<FPVec3> = (0..6).map(|i| FPVec3::splat(FP::from_int(i))).collect();
    assert_eq!(error(&line), HullError::Degenerate);
    let flat = [v3!(0, 0, 0), v3!(1, 0, 0), v3!(0, 0, 1), v3!(1, 0, 1), v3!(0.5, 0, 0.5)];
    assert_eq!(error(&flat), HullError::Degenerate);
    assert_eq!(error(&box_points(v3!(1, 0.01, 1))), HullError::TooThin);
    assert_eq!(error(&box_points(v3!(101, 1, 1))), HullError::CoordinateOutOfRange);
    let sphere: Vec<FPVec3> = random_points(1, 250, fp!(5)).iter().map(|p| p.normalize_or_zero() * fp!(5)).collect();
    assert_eq!(error(&sphere), HullError::TooManyFaces);
    assert_eq!(error(&rings(24, &[(3, -1), (4, 0), (3, 1)])), HullError::TooManyVertices);
    assert_eq!(error(&rings(40, &[(4, -1), (4, 1)])), HullError::TooManyFaceVertices);
}

/// `sides` points on a circle of each `(radius, height)`.
fn rings(sides: i32, levels: &[(i32, i32)]) -> Vec<FPVec3> {
    let mut points = vec![];
    for &(radius, height) in levels {
        for i in 0..sides {
            let (sine, cosine) = (FP::TWO_PI * i / sides).sin_cos();
            points.push(FPVec3::new(cosine * radius, FP::from_int(height), sine * radius));
        }
    }
    points
}

#[test]
fn the_coordinate_limit_builds_without_overflow() {
    let hull = Hull::from_points(&box_points(v3!(100, 100, 100))).unwrap();
    assert_eq!(hull.volume(), FP::from_int(8_000_000));
    assert_eq!(hull.face_count(), 6);
    assert!(Hull::from_points(&random_points(3, 40, fp!(100))).is_ok());
}

#[test]
fn content_hash_follows_the_data() {
    let set = sample_hulls();
    assert_eq!(set.content_hash(), sample_hulls().content_hash());
    let other = HullSet::new(vec![Hull::from_points(&box_points(v3!(0.5, 0.5, 0.51))).unwrap()]);
    let cube = HullSet::new(vec![Hull::from_points(&box_points(v3!(0.5, 0.5, 0.5))).unwrap()]);
    assert_ne!(other.content_hash(), cube.content_hash());
    assert_ne!(cube.content_hash(), HullSet::default().content_hash());
    assert!(cube.shape(1).is_none() && cube.body(FPVec3::ZERO, 1, FP::ONE).is_none());
}
