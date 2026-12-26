//! Box/hull and hull/hull contacts: SAT over the face normals and the edge
//! pairs that bound a face of the Minkowski difference, then clipping of the
//! incident face by the reference face. Everything runs in the frame of the
//! first shape.

use orr_fp::{fp, FPMat3, FPVec3, FP};

use super::edge_axis::{edge_axis, EdgeAxis};
use super::polytope::{BoxPolytope, Edge, Face, Polytope};
use super::{HullSet, MAX_HULL_FACES, MAX_HULL_VERTICES};
use crate::collide::{clip_poly, reduce_points, Manifold, Poly, MAX_CLIPPED_CORNERS};
use crate::fastmath::unit;
use crate::geom::{closest_seg_seg, Xf};
use crate::types::{Shape, SHAPE_BOX, SHAPE_HULL};

/// Faces are preferred over edges, and the first shape over the second, by
/// this much separation.
const PREFERENCE: FP = fp!(0.01);
/// Face contact ids of one reference face start at a multiple of this.
const FACE_ID_STRIDE: u32 = 1024;
/// Edge contact ids are `EDGE_ID + first * EDGE_ID_STRIDE + second`.
const EDGE_ID_STRIDE: u32 = 256;
/// Id of an edge contact, above every face contact id.
const EDGE_ID: u32 = 1 << 24;

/// The second hull moved into the frame of the first, on the stack. Vertices
/// are placed first; faces and edges only for pairs that are still close.
struct Placed {
    rotation: FPMat3,
    offset: FPVec3,
    vertices: [FPVec3; MAX_HULL_VERTICES],
    faces: [Face; MAX_HULL_FACES],
    edges: [Edge; MAX_HULL_VERTICES + MAX_HULL_FACES],
}

impl Placed {
    #[inline(always)]
    fn new(source: &Polytope, rotation: FPMat3, offset: FPVec3) -> Placed {
        let mut placed = Placed {
            rotation,
            offset,
            vertices: [FPVec3::ZERO; MAX_HULL_VERTICES],
            faces: [Face::default(); MAX_HULL_FACES],
            edges: [Edge::default(); MAX_HULL_VERTICES + MAX_HULL_FACES],
        };
        for (to, &vertex) in placed.vertices.iter_mut().zip(source.vertices) {
            *to = offset + rotation.mul_vec(vertex);
        }
        placed
    }

    fn point(&self, local: FPVec3) -> FPVec3 {
        self.offset + self.rotation.mul_vec(local)
    }

    /// Face centers stay local: only a reference face needs one, see [`Placed::point`].
    #[inline(always)]
    fn place_faces_and_edges(&mut self, source: &Polytope) {
        for (to, face) in self.faces.iter_mut().zip(source.faces) {
            let normal = self.rotation.mul_vec(face.normal);
            *to = Face { normal, offset: face.offset + normal.dot(self.offset), ..*face };
        }
        for (to, edge) in self.edges.iter_mut().zip(source.edges) {
            *to = Edge { direction: self.rotation.mul_vec(edge.direction), ..*edge };
        }
    }

    fn view<'a>(&'a self, source: &Polytope<'a>) -> Polytope<'a> {
        Polytope {
            vertices: &self.vertices[..source.vertices.len()],
            faces: &self.faces[..source.faces.len()],
            indices: source.indices,
            edges: &self.edges[..source.edges.len()],
        }
    }
}

/// Contacts of a box or hull `a` against a hull `b`. A hull index that is not
/// in `hulls` gives no contacts.
pub(super) fn polytopes(a: &Shape, transform_a: &Xf, b: &Shape, transform_b: &Xf, margin: FP, hulls: &HullSet) -> Manifold {
    let Some(second) = hulls.get(b.hull) else { return Manifold::default() };
    let box_first;
    let first = match a.kind {
        SHAPE_BOX => {
            box_first = BoxPolytope::new(a.half);
            box_first.view()
        }
        SHAPE_HULL => match hulls.get(a.hull) {
            Some(hull) => hull.view(),
            None => return Manifold::default(),
        },
        _ => return Manifold::default(),
    };
    let rotation = transform_a.r.transpose().mul_mat(&transform_b.r);
    let offset = transform_a.r.tmul_vec(transform_b.p - transform_a.p);
    let source = second.view();
    let mut placed = Placed::new(&source, rotation, offset);
    // Most pairs that do not touch are separated by a face of the first shape.
    let placed_vertices = &placed.vertices[..source.vertices.len()];
    let Some(face_a) = face_axis(&first, placed_vertices, margin, FP::MIN) else { return Manifold::default() };
    placed.place_faces_and_edges(&source);
    let mut manifold = contacts(&first, &placed, &source, face_a, margin);
    manifold.normal = transform_a.r.mul_vec(manifold.normal);
    for point in &mut manifold.pts[..manifold.count] {
        point.point = transform_a.to_world(point.point);
    }
    manifold
}

/// True if two polytopes overlap or touch: no face or edge axis separates them.
pub(super) fn polytopes_touch(first: &Polytope, transform_a: &Xf, second: &Polytope, transform_b: &Xf) -> bool {
    let rotation = transform_a.r.transpose().mul_mat(&transform_b.r);
    let offset = transform_a.r.tmul_vec(transform_b.p - transform_a.p);
    let mut placed = Placed::new(second, rotation, offset);
    if face_axis(first, &placed.vertices[..second.vertices.len()], FP::ZERO, FP::ZERO).is_none() {
        return false;
    }
    placed.place_faces_and_edges(second);
    let second = &placed.view(second);
    face_axis(second, first.vertices, FP::ZERO, FP::ZERO).is_some() && edge_axis(first, second, FP::ZERO).is_ok()
}

/// The face of `of` that `points` are farthest outside of, unless some face
/// separates them by more than `margin`. Only faces above `floor` are told
/// apart; with none, the result is `(floor, 0)`. `floor` is at most `margin`.
// Forced inline: the sensor test is a second caller, which made hull contacts slower.
#[inline(always)]
fn face_axis(of: &Polytope, points: &[FPVec3], margin: FP, floor: FP) -> Option<(FP, usize)> {
    let mut best = (floor, 0);
    let mut lowest = 0;
    for (i, face) in of.faces.iter().enumerate() {
        let Some((separation, support)) = clearance_above(face, points, lowest, best.0) else { continue };
        if separation > margin {
            return None;
        }
        best = (separation, i);
        lowest = support;
    }
    Some(best)
}

/// [`Polytope::clearance`] with the index of the lowest point, or `None` as
/// soon as a point shows it is not above `floor`. `first` is tried first.
fn clearance_above(face: &Face, points: &[FPVec3], first: usize, floor: FP) -> Option<(FP, usize)> {
    let height = |point: FPVec3| face.normal.dot(point) - face.offset;
    let mut lowest = (height(points[first]), first);
    if lowest.0 <= floor {
        return None;
    }
    for (i, &point) in points.iter().enumerate() {
        let here = height(point);
        if here < lowest.0 {
            if here <= floor {
                return None;
            }
            lowest = (here, i);
        }
    }
    Some(lowest)
}

fn contacts(a: &Polytope, placed: &Placed, source: &Polytope, face_a: (FP, usize), margin: FP) -> Manifold {
    let mut manifold = Manifold::default();
    let b = &placed.view(source);
    // A face of `b` only matters if it beats `face_a` by the preference.
    let floor = (face_a.0 + PREFERENCE).min(margin);
    let Some(face_b) = face_axis(b, a.vertices, margin, floor) else { return manifold };
    let Ok(edge) = edge_axis(a, b, margin) else { return manifold };
    let use_second = face_b.0 > face_a.0 + PREFERENCE;
    let face_separation = if use_second { face_b.0 } else { face_a.0 };
    if let Some(edge) = edge.filter(|edge| edge.separation > face_separation + PREFERENCE) {
        edge_contact(&mut manifold, a, b, edge, margin);
        return manifold;
    }
    if use_second {
        let center = placed.point(source.faces[face_b.1].center);
        face_contacts(&mut manifold, b, a, (face_b.1, center), face_b.1 as u32 * 2 + 1, margin);
        manifold.normal = -b.faces[face_b.1].normal;
    } else {
        face_contacts(&mut manifold, a, b, (face_a.1, a.faces[face_a.1].center), face_a.1 as u32 * 2, margin);
        manifold.normal = a.faces[face_a.1].normal;
    }
    if let (0, Some(edge)) = (manifold.count, edge) {
        edge_contact(&mut manifold, a, b, edge, margin);
    }
    manifold.finish();
    manifold
}

fn edge_contact(manifold: &mut Manifold, a: &Polytope, b: &Polytope, axis: EdgeAxis, margin: FP) {
    let ends = |shape: &Polytope, edge: &Edge| {
        (shape.vertices[usize::from(edge.v0)], shape.vertices[usize::from(edge.v1)])
    };
    let (p1, q1) = ends(a, &a.edges[axis.first]);
    let (p2, q2) = ends(b, &b.edges[axis.second]);
    let (s, t) = closest_seg_seg(p1, q1, p2, q2);
    let on_a = p1 + (q1 - p1) * s;
    let on_b = p2 + (q2 - p2) * t;
    let separation = (on_b - on_a).dot(axis.normal);
    if separation <= margin {
        manifold.normal = axis.normal;
        let id = EDGE_ID + (axis.first as u32) * EDGE_ID_STRIDE + axis.second as u32;
        manifold.push((on_a + on_b) * FP::HALF, separation, id);
    }
}

/// Clips the face of `incident` that faces the reference face by the prism
/// over the reference face, and keeps the points within `margin`. The
/// reference face is given by its index and center.
fn face_contacts(manifold: &mut Manifold, reference: &Polytope, incident: &Polytope, (index, center): (usize, FPVec3), code: u32, margin: FP) {
    let face = &reference.faces[index];
    let normal = face.normal;
    let Some(facing) = incident.faces.iter().min_by_key(|other| other.normal.dot(normal)) else { return };
    let mut polygon = Poly::<MAX_CLIPPED_CORNERS>::default();
    for &i in incident.face_indices(facing) {
        polygon.push(incident.vertices[usize::from(i)]);
    }
    for side in 0..usize::from(face.count) {
        let (from, outward) = reference.wall(face, side);
        polygon = clip_poly(&polygon, from, outward, FP::ZERO);
        if polygon.n == 0 {
            return;
        }
    }
    let mut points = [(FPVec3::ZERO, FP::ZERO); MAX_CLIPPED_CORNERS];
    let mut count = 0;
    for &corner in &polygon.p[..polygon.n] {
        let separation = normal.dot(corner) - face.offset;
        if separation <= margin {
            points[count] = (corner - normal * (separation * FP::HALF), separation);
            count += 1;
        }
    }
    let (from, to) = reference.side(face, 0);
    let first = unit(to - from);
    reduce_points(manifold, &points[..count], center, (first, normal.cross(first)), FACE_ID_STRIDE * code);
}

#[cfg(test)]
#[path = "collide_tests.rs"]
mod tests;
