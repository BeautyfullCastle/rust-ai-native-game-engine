//! Turns the merged outlines into the face, index and edge tables of a
//! [`Hull`] and applies the size limits.

use orr_fp::{FPVec3, FP};

use super::build::has_edge;
use super::integer::{unit_of, vector};
use super::mass::Solid;
use super::merge::area_vector;
use super::polytope::{Edge, Face};
use super::{Hull, HullError, MAX_HULL_FACES, MAX_HULL_FACE_VERTICES, MAX_HULL_VERTICES, MIN_HULL_THICKNESS};

pub(super) fn assemble(solid: Solid) -> Result<Hull, HullError> {
    if solid.loops.len() > MAX_HULL_FACES {
        return Err(HullError::TooManyFaces);
    }
    if solid.loops.iter().any(|boundary| boundary.len() > MAX_HULL_FACE_VERTICES) {
        return Err(HullError::TooManyFaceVertices);
    }
    // Points inside merged faces or inside the hull are not vertices.
    let used: Vec<usize> = (0..solid.points.len()).filter(|i| solid.loops.iter().any(|boundary| boundary.contains(i))).collect();
    if used.len() > MAX_HULL_VERTICES {
        return Err(HullError::TooManyVertices);
    }
    let vertices: Vec<FPVec3> = used.iter().map(|&i| vector(solid.points[i])).collect();
    let mut indices: Vec<u8> = Vec::new();
    let mut faces = Vec::with_capacity(solid.loops.len());
    for boundary in &solid.loops {
        let normal = unit_of(area_vector(&solid.points, boundary));
        let first = indices.len() as u16;
        for &point in boundary {
            indices.push(vertex_of(&used, point)?);
        }
        faces.push(face(&vertices, &indices[usize::from(first)..], normal, first)?);
    }
    let edges = edges(&solid, &used, &vertices)?;
    let half_extents = vertices.iter().fold(FPVec3::ZERO, |half, vertex| half.max(vertex.abs()));
    Ok(Hull {
        vertices,
        faces,
        indices,
        edges,
        half_extents,
        volume: solid.volume,
        unit_inertia: solid.unit_inertia,
        origin: solid.origin,
        orientation: solid.orientation,
    })
}

/// Vertex index of welded point `point`.
fn vertex_of(used: &[usize], point: usize) -> Result<u8, HullError> {
    used.binary_search(&point).map(|vertex| vertex as u8).map_err(|_| HullError::Degenerate)
}

fn face(vertices: &[FPVec3], boundary: &[u8], normal: FPVec3, first: u16) -> Result<Face, HullError> {
    let heights = vertices.iter().map(|&vertex| normal.dot(vertex));
    let (lowest, offset) = heights.fold((FP::MAX, FP::MIN), |(low, high), h| (low.min(h), high.max(h)));
    if offset - lowest < MIN_HULL_THICKNESS {
        return Err(HullError::TooThin);
    }
    let sum = boundary.iter().fold(FPVec3::ZERO, |sum, &i| sum + vertices[usize::from(i)]);
    let center = sum / FP::from_int(boundary.len() as i32);
    Ok(Face { normal, offset, center, first, count: boundary.len() as u16 })
}

fn edges(solid: &Solid, used: &[usize], vertices: &[FPVec3]) -> Result<Vec<Edge>, HullError> {
    let mut edges = Vec::new();
    for (face0, boundary) in solid.loops.iter().enumerate() {
        for (i, &from) in boundary.iter().enumerate() {
            let to = boundary[(i + 1) % boundary.len()];
            // Each edge is stored once, from the face that runs it upwards.
            if from > to {
                continue;
            }
            let twin = solid.loops.iter().position(|other| has_edge(other, to, from));
            let face1 = twin.ok_or(HullError::Degenerate)? as u8;
            let (v0, v1) = (vertex_of(used, from)?, vertex_of(used, to)?);
            let direction = (vertices[usize::from(v1)] - vertices[usize::from(v0)]).normalize_or_zero();
            edges.push(Edge { v0, v1, face0: face0 as u8, face1, direction });
        }
    }
    Ok(edges)
}
