//! Ray against a hull grown by a radius: the faces pushed out by the radius
//! over their polygons, plus a capsule around every edge.

use orr_fp::{FPVec3, FP};

use super::polytope::Polytope;
use super::Hull;
use crate::fastmath::div;
use crate::query::{ray_capsule, Hit};

/// The ray `origin + t * direction` in the hull frame, `t` in `[0, max]`.
pub(crate) fn ray_hull(hull: &Hull, origin: FPVec3, direction: FPVec3, radius: FP, max: FP) -> Hit {
    let shape = hull.view();
    if radius == FP::ZERO {
        return ray_faces(&shape, origin, direction, max);
    }
    if starts_within(&shape, origin, radius) {
        return Some((FP::ZERO, -direction));
    }
    let mut best: Hit = None;
    let mut consider = |hit: Hit| {
        if let Some((t, normal)) = hit {
            if best.is_none_or(|(nearest, _)| t < nearest) {
                best = Some((t, normal));
            }
        }
    };
    for face in shape.faces {
        let slope = face.normal.dot(direction);
        let height = face.normal.dot(origin) - face.offset - radius;
        if slope < FP::ZERO && height >= FP::ZERO {
            let t = div(height, -slope);
            if t <= max && shape.over_face(face, origin + direction * t) {
                consider(Some((t, face.normal)));
            }
        }
    }
    for edge in shape.edges {
        let (from, to) = (shape.vertices[usize::from(edge.v0)], shape.vertices[usize::from(edge.v1)]);
        consider(ray_capsule(from, to, radius, origin, direction, max));
    }
    best
}

/// True if `origin` is inside the hull or within `radius` over a face. Points
/// near edges are covered by the edge capsules.
fn starts_within(shape: &Polytope, origin: FPVec3, radius: FP) -> bool {
    let height = |i: usize| shape.faces[i].normal.dot(origin) - shape.faces[i].offset;
    let faces = 0..shape.faces.len();
    faces.clone().all(|i| height(i) <= FP::ZERO)
        || faces.into_iter().any(|i| {
            (FP::ZERO..=radius).contains(&height(i)) && shape.over_face(&shape.faces[i], origin)
        })
}

fn ray_faces(shape: &Polytope, origin: FPVec3, direction: FPVec3, max: FP) -> Hit {
    let (mut enter, mut leave) = (FP::MIN, FP::MAX);
    let mut normal = -direction;
    for face in shape.faces {
        let height = face.normal.dot(origin) - face.offset;
        let slope = face.normal.dot(direction);
        if slope == FP::ZERO {
            if height > FP::ZERO {
                return None;
            }
            continue;
        }
        let t = div(-height, slope);
        if slope > FP::ZERO {
            leave = leave.min(t);
        } else if t > enter {
            (enter, normal) = (t, face.normal);
        }
    }
    if shape.faces.iter().all(|face| face.normal.dot(origin) <= face.offset) {
        return Some((FP::ZERO, -direction));
    }
    (enter <= leave && leave >= FP::ZERO && enter <= max).then(|| (enter.max(FP::ZERO), normal))
}
