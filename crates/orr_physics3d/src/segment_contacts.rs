//! A convex shape against a bare line segment, for static geometry adapters.

use orr_fp::{FPMat3, FPQuat, FPVec3, FP};

use crate::collide::{seg_box_ends, seg_seg_ends, Manifold};
use crate::geom::{segment_of, Xf};
use crate::hull::HullSet;
use crate::types::{Shape, SHAPE_BOX, SHAPE_HULL};

/// One point where a segment touches a shape.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SegmentContact {
    /// World point midway between the two surfaces.
    pub point: FPVec3,
    /// Signed separation along the normal, negative for penetration.
    pub separation: FP,
}

/// Up to four points that share one normal.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SegmentContacts {
    /// Unit normal from the segment to the shape.
    pub normal: FPVec3,
    /// How many of `points` are used.
    pub count: u32,
    /// The contact points.
    pub points: [SegmentContact; 4],
}

/// Contacts of the segment `from..to` and `shape` posed at `position` and
/// `rotation`, up to `margin` apart, from the narrow phase of body pairs.
/// A hull that is not in `hulls` gives no contacts.
pub fn segment_contacts(
    shape: &Shape,
    position: FPVec3,
    rotation: FPQuat,
    hulls: Option<&HullSet>,
    (from, to): (FPVec3, FPVec3),
    margin: FP,
) -> SegmentContacts {
    let pose = Xf { p: position, r: FPMat3::from_quat(rotation) };
    let ends = (from, to);
    let manifold = match shape.kind {
        SHAPE_BOX => seg_box_ends(ends, FP::ZERO, shape, &pose, margin),
        SHAPE_HULL => hulls.map_or_else(Manifold::default, |hulls| {
            crate::hull::ends_with_hull(ends, FP::ZERO, shape, &pose, margin, hulls)
        }),
        _ => seg_seg_ends(ends, FP::ZERO, segment_of(shape, &pose), shape.radius, margin),
    };
    // a radius 0 segment can end up very close, where the length of the gap is too coarse
    let normal = (manifold.normal * FP::from_int(256)).normalize_or_zero();
    let mut out = SegmentContacts { normal, count: manifold.count as u32, ..Default::default() };
    for (to, from) in out.points.iter_mut().zip(&manifold.pts[..manifold.count]) {
        *to = SegmentContact { point: from.point, separation: from.sep };
    }
    out
}
