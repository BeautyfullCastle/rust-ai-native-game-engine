//! The edge pair part of the separating axis test.
//!
//! A pair counts only if the arcs of the two edges cross on the Gauss map, so
//! that it spans a face of the Minkowski difference. The faces of the second
//! shape are sorted once per edge of the first, which leaves only the edges
//! that cross its plane to look at.

use orr_fp::{fp, FPVec3, FP};

use super::polytope::Polytope;
use super::{MAX_HULL_FACES, MAX_HULL_VERTICES};
use crate::fastmath::{sqrt, vdiv};

/// Edge pairs with a smaller squared sine are parallel.
const PARALLEL: FP = fp!(0.0025);

/// A set of edges of one hull, bit `j` for edge `j`.
type EdgeSet = u128;
const _: () = assert!(MAX_HULL_VERTICES + MAX_HULL_FACES <= EdgeSet::BITS as usize);

#[derive(Clone, Copy)]
pub(super) struct EdgeAxis {
    pub separation: FP,
    /// From the first shape to the second.
    pub normal: FPVec3,
    pub first: usize,
    pub second: usize,
}

/// Raw dot product of two vectors no longer than a few units, where it fits
/// in 64 bits.
fn raw_dot(u: FPVec3, v: FPVec3) -> i64 {
    let part = |u: FP, v: FP| u.raw().wrapping_mul(v.raw());
    part(u.x, v.x).wrapping_add(part(u.y, v.y)).wrapping_add(part(u.z, v.z))
}

/// The edges of one shape listed by the faces next to them.
struct FaceEdges {
    around: [EdgeSet; MAX_HULL_FACES],
    /// Edges that have the face as `face0`.
    owned: [EdgeSet; MAX_HULL_FACES],
}

impl FaceEdges {
    fn new(shape: &Polytope) -> FaceEdges {
        let mut sets = FaceEdges { around: [0; MAX_HULL_FACES], owned: [0; MAX_HULL_FACES] };
        for (j, edge) in shape.edges.iter().enumerate() {
            sets.around[usize::from(edge.face0)] |= 1 << j;
            sets.around[usize::from(edge.face1)] |= 1 << j;
            sets.owned[usize::from(edge.face0)] |= 1 << j;
        }
        sets
    }

    /// The edges of `shape` whose negated face normals lie on both sides of the
    /// plane across `direction`, and among them those with `face0` above it.
    fn crossing(&self, shape: &Polytope, direction: FPVec3) -> (EdgeSet, EdgeSet) {
        let (mut above, mut on) = (0u64, 0u64);
        for (f, face) in shape.faces.iter().enumerate() {
            let dot = raw_dot(face.normal, direction);
            above |= u64::from(dot < 0) << f;
            on |= u64::from(dot == 0) << f;
        }
        // An edge with both faces above cancels out, which leaves the edges between above and not above.
        let (mut crossing, mut rising) = (0, 0);
        while above != 0 {
            let f = above.trailing_zeros() as usize;
            above &= above - 1;
            crossing ^= self.around[f];
            rising ^= self.owned[f];
        }
        while on != 0 {
            crossing &= !self.around[on.trailing_zeros() as usize];
            on &= on - 1;
        }
        (crossing, rising)
    }
}

/// The best edge pair axis, or `Err` if one separates by more than `margin`.
#[inline(always)]
pub(super) fn edge_axis(a: &Polytope, b: &Polytope, margin: FP) -> Result<Option<EdgeAxis>, ()> {
    let mut best: Option<EdgeAxis> = None;
    let sets = FaceEdges::new(b);
    for (i, edge_a) in a.edges.iter().enumerate() {
        let on_a = a.vertices[usize::from(edge_a.v0)];
        let normal_a0 = a.faces[usize::from(edge_a.face0)].normal;
        let normal_a1 = a.faces[usize::from(edge_a.face1)].normal;
        let (mut crossing, rising) = sets.crossing(b, edge_a.direction);
        while crossing != 0 {
            let j = crossing.trailing_zeros() as usize;
            crossing &= crossing - 1;
            let edge_b = &b.edges[j];
            let side = if rising >> j & 1 == 1 { 1 } else { -1 };
            if raw_dot(normal_a1, edge_b.direction).signum() != side || raw_dot(normal_a0, edge_b.direction).signum() != -side {
                continue;
            }
            let cross = edge_a.direction.cross(edge_b.direction);
            let square = cross.length_sq();
            if square < PARALLEL {
                continue;
            }
            let mut normal = vdiv(cross, sqrt(square));
            // The first shape surrounds the origin of this frame.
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
