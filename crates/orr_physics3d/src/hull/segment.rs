//! Sphere and capsule against hull, in the hull frame. Apart, the contact
//! follows the closest points; when the segment reaches into the hull, the
//! axis of least penetration.

use orr_fp::{fp, FPVec3, FP};

use super::polytope::{Face, Polytope};
use super::HullSet;
use crate::collide::Manifold;
use crate::fastmath::{div, length, unit, vdiv};
use crate::geom::{closest_seg_seg, dotr, segment_of, Xf};
use crate::types::Shape;

/// A normal this close to a face normal takes the face, so a capsule lies flat.
const ALIGNED: FP = fp!(0.98);
/// A shorter clipped segment gives one point.
const SHORT: FP = fp!(0.004);
/// Edge axes win only if they are this much shallower than the best face.
const PREFERENCE: FP = fp!(0.005);
/// Closer points (raw units) give no reliable normal, as for segment/box.
const MINIMUM_DISTANCE_RAW: i64 = 16;
/// Id of the single point of an edge or corner contact.
const EDGE_ID: u32 = 1 << 24;

struct Segment {
    start: FPVec3,
    delta: FPVec3,
    radius: FP,
}

impl Segment {
    /// The axis of the sphere or capsule `shape` in the frame of `hull`.
    fn new(shape: &Shape, transform: &Xf, hull: &Xf) -> Segment {
        Segment::from_ends(segment_of(shape, transform), shape.radius, hull)
    }

    fn from_ends((start, end): (FPVec3, FPVec3), radius: FP, hull: &Xf) -> Segment {
        let start = hull.to_local(start);
        Segment { start, delta: hull.to_local(end) - start, radius }
    }

    fn at(&self, t: FP) -> FPVec3 {
        self.start + self.delta * t
    }

    fn ends(&self) -> [FPVec3; 2] {
        [self.start, self.start + self.delta]
    }

    /// Parameter range on the inner side of all `planes`, each given as a
    /// point and an outward normal.
    fn clip(&self, planes: impl Iterator<Item = (FPVec3, FPVec3)>) -> Option<(FP, FP)> {
        let (mut low, mut high) = (FP::ZERO, FP::ONE);
        for (origin, outward) in planes {
            let height = (self.start - origin).dot(outward);
            let slope = self.delta.dot(outward);
            if slope == FP::ZERO {
                if height > FP::ZERO {
                    return None;
                }
                continue;
            }
            let crossing = div(-height, slope);
            if slope > FP::ZERO {
                high = high.min(crossing);
            } else {
                low = low.max(crossing);
            }
            if low > high {
                return None;
            }
        }
        Some((low, high))
    }
}

/// Contacts of the sphere or capsule `a` against the hull `b`; the normal
/// points from `a` to `b`. A hull index not in `hulls` gives no contacts.
pub(super) fn segment_hull(a: &Shape, transform_a: &Xf, b: &Shape, transform_b: &Xf, margin: FP, hulls: &HullSet) -> Manifold {
    ends_hull(segment_of(a, transform_a), a.radius, b, transform_b, margin, hulls)
}

/// [`segment_hull`] for a segment given by its world end points.
pub(super) fn ends_hull(ends: (FPVec3, FPVec3), radius: FP, b: &Shape, transform_b: &Xf, margin: FP, hulls: &HullSet) -> Manifold {
    let mut manifold = Manifold::default();
    let Some(hull) = hulls.get(b.hull) else { return manifold };
    let segment = Segment::from_ends(ends, radius, transform_b);
    let shape = hull.view();
    if shape.faces.iter().any(|face| Polytope::clearance(face, &segment.ends()) > segment.radius + margin) {
        return manifold;
    }
    let inside = inside(&shape, &segment);
    let apart = match inside {
        Some(_) => false,
        None => separated(&mut manifold, &shape, &segment, margin),
    };
    if !apart {
        let middle = inside.map_or(FP::HALF, |(low, high)| (low + high) * FP::HALF);
        penetrating(&mut manifold, &shape, &segment, middle, margin);
    }
    manifold.normal = transform_b.r.mul_vec(-manifold.normal);
    for point in &mut manifold.pts[..manifold.count] {
        point.point = transform_b.to_world(point.point);
    }
    manifold.finish();
    manifold
}

/// Parameter range of the segment inside the hull.
fn inside(shape: &Polytope, segment: &Segment) -> Option<(FP, FP)> {
    segment.clip(shape.faces.iter().map(|face| (face.normal * face.offset, face.normal)))
}

/// True if the sphere or capsule `a` and the hull overlap or touch.
pub(super) fn segment_touches(a: &Shape, transform_a: &Xf, shape: &Polytope, transform_b: &Xf) -> bool {
    let segment = Segment::new(a, transform_a, transform_b);
    if shape.faces.iter().any(|face| Polytope::clearance(face, &segment.ends()) > segment.radius) {
        return false;
    }
    let reach = i128::from(segment.radius.raw());
    inside(shape, &segment).is_some() || closest(shape, &segment).2 <= reach * reach
}

/// Closest points of a segment that misses the hull: parameter, hull point,
/// squared distance in raw Q32.
fn closest(shape: &Polytope, segment: &Segment) -> (FP, FPVec3, i128) {
    let mut best = (FP::ZERO, FPVec3::ZERO, i128::MAX);
    let mut consider = |t: FP, on_hull: FPVec3| {
        let gap = segment.at(t) - on_hull;
        let square = dotr(gap, gap);
        if square < best.2 {
            best = (t, on_hull, square);
        }
    };
    for face in shape.faces {
        for (t, end) in [FP::ZERO, FP::ONE].into_iter().zip(segment.ends()) {
            let height = face.normal.dot(end) - face.offset;
            if height >= FP::ZERO && shape.over_face(face, end) {
                consider(t, end - face.normal * height);
            }
        }
    }
    let [from, to] = segment.ends();
    for edge in shape.edges {
        let (p, q) = (shape.vertices[usize::from(edge.v0)], shape.vertices[usize::from(edge.v1)]);
        let (s, t) = closest_seg_seg(from, to, p, q);
        consider(s, p + (q - p) * t);
    }
    best
}

/// Contacts for a segment outside the hull, normal outward from the hull.
/// False if the two are too close for a reliable direction.
fn separated(manifold: &mut Manifold, shape: &Polytope, segment: &Segment, margin: FP) -> bool {
    let (t, on_hull, square) = closest(shape, segment);
    let limit = i128::from((segment.radius + margin).raw());
    if square > limit * limit {
        return true;
    }
    let gap = segment.at(t) - on_hull;
    let distance = length(gap);
    if distance.raw() < MINIMUM_DISTANCE_RAW {
        return false;
    }
    let normal = vdiv(gap, distance);
    let flattest = shape.faces.iter().enumerate().max_by_key(|(_, face)| face.normal.dot(normal));
    if let Some((index, face)) = flattest.filter(|(_, face)| face.normal.dot(normal) >= ALIGNED) {
        face_points(manifold, shape, segment, index, face, margin);
        if manifold.count > 0 {
            return true;
        }
    }
    manifold.normal = normal;
    let point = (segment.at(t) - normal * segment.radius + on_hull) * FP::HALF;
    manifold.push(point, distance - segment.radius, EDGE_ID);
    true
}

/// Least penetration over the face normals and the edge/segment axes.
fn penetrating(manifold: &mut Manifold, shape: &Polytope, segment: &Segment, middle: FP, margin: FP) {
    let depth = |face: &Face| Polytope::clearance(face, &segment.ends()) - segment.radius;
    let Some((index, face)) = shape.faces.iter().enumerate().max_by_key(|(i, face)| (depth(face), usize::MAX - i))
    else {
        return;
    };
    let mut best = (depth(face) + PREFERENCE, None);
    let along = unit(segment.delta);
    for edge in shape.edges {
        let normals = [edge.face0, edge.face1].map(|i| shape.faces[usize::from(i)].normal);
        // The arc of the edge must cross the great circle of the segment.
        if dotr(normals[0], along).signum() * dotr(normals[1], along).signum() >= 0 {
            continue;
        }
        let mut normal = unit(edge.direction.cross(along));
        // parallel to the edge after rounding: no axis, the faces cover it
        if normal == FPVec3::ZERO {
            continue;
        }
        if normal.dot(normals[0] + normals[1]) < FP::ZERO {
            normal = -normal;
        }
        let separation = normal.dot(segment.start - shape.vertices[usize::from(edge.v0)]) - segment.radius;
        if separation > best.0 {
            best = (separation, Some(normal));
        }
    }
    if let (separation, Some(normal)) = best {
        manifold.normal = normal;
        let point = segment.at(middle) - normal * (segment.radius + separation * FP::HALF);
        manifold.push(point, separation, EDGE_ID + 1);
        return;
    }
    face_points(manifold, shape, segment, index, face, margin);
    if manifold.count == 0 {
        manifold.normal = face.normal;
        let separation = face.normal.dot(segment.at(middle)) - face.offset - segment.radius;
        let point = segment.at(middle) - face.normal * (segment.radius + separation * FP::HALF);
        manifold.push(point, separation, index as u32 * 4 + 2);
    }
}

/// Up to two points of the part of the segment over `face`.
fn face_points(manifold: &mut Manifold, shape: &Polytope, segment: &Segment, index: usize, face: &Face, margin: FP) {
    let walls = (0..usize::from(face.count)).map(|i| shape.wall(face, i));
    let Some((low, high)) = segment.clip(walls) else { return };
    let long = high - low > SHORT;
    let samples = if long { [(low, 0), (high, 1)] } else { [((low + high) * FP::HALF, 2), (FP::ZERO, 3)] };
    for &(t, part) in samples.iter().take(if long { 2 } else { 1 }) {
        let on_segment = segment.at(t);
        let separation = face.normal.dot(on_segment) - face.offset - segment.radius;
        if separation <= margin {
            manifold.normal = face.normal;
            let point = on_segment - face.normal * (segment.radius + separation * FP::HALF);
            manifold.push(point, separation, index as u32 * 4 + part);
        }
    }
}
