//! [`touch`] against the contact manifolds of the narrow phase.

use orr_fp::{fp, FPMat3, FPQuat, FPVec3, FrameRng, FP};

use super::*;
use crate::collide::collide;
use crate::Hull;

/// The two tests round differently, so they are compared with contacts this
/// much apart (a touch needs one) and this deep (one means a touch). box/box
/// alone pads its axes by up to 0.006 at these sizes.
const TOLERANCE: FP = fp!(0.01);

fn hulls() -> HullSet {
    let mut rng = FrameRng::new(7);
    let mut part = || rng.range_fp(-FP::HALF, FP::HALF);
    let rock: Vec<FPVec3> = (0..24).map(|_| FPVec3::new(part(), part(), part())).collect();
    let corner = |x: i32, y: i32, z: i32| FPVec3::new(FP::from_int(x), FP::from_int(y), FP::from_int(z)) * fp!(0.6);
    let tetrahedron = [corner(1, 1, 1), corner(1, -1, -1), corner(-1, 1, -1), corner(-1, -1, 1)];
    HullSet::new(vec![Hull::from_points(&rock).unwrap(), Hull::from_points(&tetrahedron).unwrap()])
}

fn shapes(hulls: &HullSet) -> Vec<Shape> {
    vec![
        Shape::sphere(fp!(0.4)),
        Shape::capsule(fp!(0.6), fp!(0.2)),
        Shape::cuboid(fp!(0.5), fp!(0.3), fp!(0.7)),
        // A zone that can hold any of the others.
        Shape::cuboid(fp!(2), fp!(2), fp!(2)),
        hulls.shape(0).unwrap(),
        hulls.shape(1).unwrap(),
    ]
}

#[test]
fn touch_agrees_with_the_contacts_of_every_shape_pair() {
    let hulls = hulls();
    let shapes = shapes(&hulls);
    let mut rng = FrameRng::new(31);
    for (i, a) in shapes.iter().enumerate() {
        for b in &shapes[i..] {
            let (mut touching, mut apart) = (0, 0);
            for _ in 0..1500 {
                let mut placed = |reach: FP| {
                    let mut part = |reach: FP| rng.range_fp(-reach, reach);
                    let p = FPVec3::new(part(reach), part(reach), part(reach));
                    let axis = FPVec3::new(part(FP::ONE), part(FP::ONE), part(FP::ONE)).normalize_or_zero();
                    Xf { p, r: FPMat3::from_quat(FPQuat::from_axis_angle(axis, part(fp!(3)))) }
                };
                let reach = (a.bounding_radius() + b.bounding_radius()) * FP::from_ratio(8, 10);
                let (xa, xb) = (placed(FP::ONE), placed(reach));
                let touched = touch(a, &xa, b, &xb, Some(&hulls));
                let contacts = |margin| collide(a, &xa, b, &xb, margin, Some(&hulls)).count > 0;
                if touched {
                    touching += 1;
                    assert!(contacts(TOLERANCE), "touch without a contact: {a:?} {xa:?} {b:?} {xb:?}");
                } else {
                    apart += 1;
                    assert!(!contacts(-TOLERANCE), "contact without touch: {a:?} {xa:?} {b:?} {xb:?}");
                }
                if a.kind == b.kind {
                    assert_eq!(touched, touch(b, &xb, a, &xa, Some(&hulls)), "order matters: {a:?} {xa:?} {b:?} {xb:?}");
                }
            }
            assert!(touching > 50 && apart > 50, "{a:?} {b:?}: {touching} touching, {apart} apart");
        }
    }
}

#[test]
fn hulls_without_data_touch_nothing() {
    let hulls = hulls();
    let hull = hulls.shape(0).unwrap();
    let missing = Shape { hull: 9, ..hull };
    let here = Xf { p: FPVec3::ZERO, r: FPMat3::from_quat(FPQuat::IDENTITY) };
    for a in [Shape::sphere(FP::ONE), Shape::cuboid(FP::ONE, FP::ONE, FP::ONE), hull] {
        assert!(touch(&a, &here, &hull, &here, Some(&hulls)));
        assert!(!touch(&a, &here, &hull, &here, None));
        assert!(!touch(&a, &here, &missing, &here, Some(&hulls)));
    }
}
