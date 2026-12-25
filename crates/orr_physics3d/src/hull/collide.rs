//! Box/hull and hull/hull contacts: SAT over the face normals and the edge
//! pairs that bound a face of the Minkowski difference, then clipping of the
//! incident face by the reference face. Everything runs in the frame of the
//! first shape.

use orr_fp::{fp, FPMat3, FPVec3, FP};

use super::polytope::{BoxPolytope, Edge, Face, Polytope};
use super::{HullSet, MAX_HULL_FACES, MAX_HULL_VERTICES};
use crate::collide::{clip_poly, reduce_points, Manifold, Poly, MAX_CLIPPED_CORNERS};
use crate::fastmath::{sqrt, unit, vdiv};
use crate::geom::{closest_seg_seg, dotr, Xf};
use crate::types::{Shape, SHAPE_BOX, SHAPE_HULL};

/// Faces are preferred over edges, and the first shape over the second, by
/// this much separation.
const PREFERENCE: FP = fp!(0.01);
/// Edge pairs with a smaller squared sine are parallel.
const PARALLEL: FP = fp!(0.0025);
/// Face contact ids of one reference face start at a multiple of this.
const FACE_ID_STRIDE: u32 = 1024;
/// Edge contact ids are `EDGE_ID + first * EDGE_ID_STRIDE + second`.
const EDGE_ID_STRIDE: u32 = 256;
/// Id of an edge contact, above every face contact id.
const EDGE_ID: u32 = 1 << 24;

/// The second hull moved into the frame of the first, on the stack.
struct Placed {
    vertices: [FPVec3; MAX_HULL_VERTICES],
    faces: [Face; MAX_HULL_FACES],
    edges: [Edge; MAX_HULL_VERTICES + MAX_HULL_FACES],
}

impl Placed {
    fn new(source: &Polytope, rotation: FPMat3, offset: FPVec3) -> Placed {
        let mut placed = Placed {
            vertices: [FPVec3::ZERO; MAX_HULL_VERTICES],
            faces: [Face::default(); MAX_HULL_FACES],
            edges: [Edge::default(); MAX_HULL_VERTICES + MAX_HULL_FACES],
        };
        for (to, &vertex) in placed.vertices.iter_mut().zip(source.vertices) {
            *to = offset + rotation.mul_vec(vertex);
        }
        for (to, face) in placed.faces.iter_mut().zip(source.faces) {
            let normal = rotation.mul_vec(face.normal);
            let center = offset + rotation.mul_vec(face.center);
            *to = Face { normal, offset: face.offset + normal.dot(offset), center, ..*face };
        }
        for (to, edge) in placed.edges.iter_mut().zip(source.edges) {
            *to = Edge { direction: rotation.mul_vec(edge.direction), ..*edge };
        }
        placed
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
    let placed = Placed::new(&source, rotation, offset);
    let mut manifold = contacts(&first, &placed.view(&source), margin);
    manifold.normal = transform_a.r.mul_vec(manifold.normal);
    for point in &mut manifold.pts[..manifold.count] {
        point.point = transform_a.to_world(point.point);
    }
    manifold
}

/// The face of `of` that `other` is farthest outside of, unless some face
/// separates them by more than `margin`.
fn face_axis(of: &Polytope, other: &Polytope, margin: FP) -> Option<(FP, usize)> {
    let mut best = (FP::MIN, 0);
    for (i, face) in of.faces.iter().enumerate() {
        let separation = Polytope::clearance(face, other.vertices);
        if separation > margin {
            return None;
        }
        if separation > best.0 {
            best = (separation, i);
        }
    }
    Some(best)
}

#[derive(Clone, Copy)]
struct EdgeAxis {
    separation: FP,
    /// From the first shape to the second.
    normal: FPVec3,
    first: usize,
    second: usize,
}

/// True if the arcs of the two edges cross on the Gauss map, so the pair
/// spans a face of the Minkowski difference.
fn spans_face(a: &Polytope, edge_a: &Edge, b: &Polytope, edge_b: &Edge) -> bool {
    let normal = |shape: &Polytope, face: u8| shape.faces[usize::from(face)].normal;
    let sign = |u: FPVec3, v: FPVec3| dotr(u, v).signum();
    let c = -normal(b, edge_b.face0);
    let d = -normal(b, edge_b.face1);
    let cba = sign(c, edge_a.direction);
    let dba = sign(d, edge_a.direction);
    if cba * dba >= 0 {
        return false;
    }
    let adc = sign(normal(a, edge_a.face0), edge_b.direction);
    let bdc = sign(normal(a, edge_a.face1), edge_b.direction);
    adc * bdc < 0 && cba * bdc > 0
}

/// The best edge pair axis, or `Err` if one separates by more than `margin`.
fn edge_axis(a: &Polytope, b: &Polytope, margin: FP) -> Result<Option<EdgeAxis>, ()> {
    let mut best: Option<EdgeAxis> = None;
    for (i, edge_a) in a.edges.iter().enumerate() {
        let on_a = a.vertices[usize::from(edge_a.v0)];
        for (j, edge_b) in b.edges.iter().enumerate() {
            if !spans_face(a, edge_a, b, edge_b) {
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

fn contacts(a: &Polytope, b: &Polytope, margin: FP) -> Manifold {
    let mut manifold = Manifold::default();
    let (Some(face_a), Some(face_b)) = (face_axis(a, b, margin), face_axis(b, a, margin)) else { return manifold };
    let Ok(edge) = edge_axis(a, b, margin) else { return manifold };
    let use_second = face_b.0 > face_a.0 + PREFERENCE;
    let face_separation = if use_second { face_b.0 } else { face_a.0 };
    if let Some(edge) = edge.filter(|edge| edge.separation > face_separation + PREFERENCE) {
        edge_contact(&mut manifold, a, b, edge, margin);
        return manifold;
    }
    if use_second {
        face_contacts(&mut manifold, b, a, face_b.1, face_b.1 as u32 * 2 + 1, margin);
        manifold.normal = -b.faces[face_b.1].normal;
    } else {
        face_contacts(&mut manifold, a, b, face_a.1, face_a.1 as u32 * 2, margin);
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
/// over the reference face, and keeps the points within `margin`.
fn face_contacts(manifold: &mut Manifold, reference: &Polytope, incident: &Polytope, index: usize, code: u32, margin: FP) {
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
    reduce_points(manifold, &points[..count], face.center, (first, normal.cross(first)), FACE_ID_STRIDE * code);
}
