//! The read view both hulls and boxes present to the narrow phase.

use orr_fp::{FPVec3, FP};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Face {
    /// Outward unit normal.
    pub normal: FPVec3,
    /// `normal . x <= offset` inside.
    pub offset: FP,
    pub center: FPVec3,
    /// Range of this face in the index table.
    pub first: u16,
    pub count: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Edge {
    pub v0: u8,
    pub v1: u8,
    /// The face that runs the edge `v0 -> v1`, and its neighbour.
    pub face0: u8,
    pub face1: u8,
    /// Unit vector from `v0` to `v1`.
    pub direction: FPVec3,
}

#[derive(Clone, Copy)]
pub(crate) struct Polytope<'a> {
    pub vertices: &'a [FPVec3],
    pub faces: &'a [Face],
    pub indices: &'a [u8],
    pub edges: &'a [Edge],
}

impl<'a> Polytope<'a> {
    pub fn face_indices(&self, face: &Face) -> &'a [u8] {
        &self.indices[usize::from(face.first)..usize::from(face.first) + usize::from(face.count)]
    }

    /// The two end points of edge `i` of `face`.
    pub fn side(&self, face: &Face, i: usize) -> (FPVec3, FPVec3) {
        let indices = self.face_indices(face);
        let at = |i: usize| self.vertices[usize::from(indices[i % indices.len()])];
        (at(i), at(i + 1))
    }

    /// Outward normal (not unit) of the prism wall over side `i` of `face`.
    pub fn wall(&self, face: &Face, i: usize) -> (FPVec3, FPVec3) {
        let (from, to) = self.side(face, i);
        (from, crate::fastmath::unit(to - from).cross(face.normal))
    }

    /// True if `point` projects onto the polygon of `face`.
    pub fn over_face(&self, face: &Face, point: FPVec3) -> bool {
        (0..usize::from(face.count)).all(|i| {
            let (from, outward) = self.wall(face, i);
            (point - from).dot(outward) <= FP::ZERO
        })
    }

    /// Height of the lowest of `points` above the plane of `face`.
    pub fn clearance(face: &Face, points: &[FPVec3]) -> FP {
        points.iter().map(|&point| face.normal.dot(point)).min().unwrap_or(FP::MAX) - face.offset
    }
}

/// Corner `i` of a box has a positive x, y, z for bit 0, 1, 2 of `i`.
const BOX_INDICES: [u8; 24] = [1, 3, 7, 5, 0, 4, 6, 2, 2, 6, 7, 3, 0, 1, 5, 4, 4, 5, 7, 6, 0, 2, 3, 1];

const fn box_edge(v0: u8, v1: u8, face0: u8, face1: u8, direction: FPVec3) -> Edge {
    Edge { v0, v1, face0, face1, direction }
}

const BOX_EDGES: [Edge; 12] = [
    box_edge(0, 1, 3, 5, FPVec3::X),
    box_edge(2, 3, 5, 2, FPVec3::X),
    box_edge(4, 5, 4, 3, FPVec3::X),
    box_edge(6, 7, 2, 4, FPVec3::X),
    box_edge(0, 2, 5, 1, FPVec3::Y),
    box_edge(1, 3, 0, 5, FPVec3::Y),
    box_edge(4, 6, 1, 4, FPVec3::Y),
    box_edge(5, 7, 4, 0, FPVec3::Y),
    box_edge(0, 4, 1, 3, FPVec3::Z),
    box_edge(1, 5, 3, 0, FPVec3::Z),
    box_edge(2, 6, 2, 1, FPVec3::Z),
    box_edge(3, 7, 0, 2, FPVec3::Z),
];

/// A box as a polytope, built on the stack.
pub(crate) struct BoxPolytope {
    vertices: [FPVec3; 8],
    faces: [Face; 6],
}

impl BoxPolytope {
    pub fn new(half: FPVec3) -> BoxPolytope {
        let vertices = core::array::from_fn(|i| {
            let part = |axis: usize| if i >> axis & 1 == 1 { half.get(axis) } else { -half.get(axis) };
            FPVec3::new(part(0), part(1), part(2))
        });
        let faces = core::array::from_fn(|i| {
            let (axis, sign) = (i / 2, if i % 2 == 0 { FP::ONE } else { FP::MINUS_ONE });
            let mut normal = FPVec3::ZERO;
            normal.set(axis, sign);
            Face { normal, offset: half.get(axis), center: normal * half.get(axis), first: i as u16 * 4, count: 4 }
        });
        BoxPolytope { vertices, faces }
    }

    pub fn view(&self) -> Polytope<'_> {
        Polytope { vertices: &self.vertices, faces: &self.faces, indices: &BOX_INDICES, edges: &BOX_EDGES }
    }
}
