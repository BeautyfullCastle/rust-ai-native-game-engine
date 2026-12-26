//! Convex hull colliders: the data built from points and the set that
//! holds it outside the frame.
//!
//! See `docs/physics3d-convex-hull.md`.

mod build;
mod collide;
mod edge_axis;
mod file;
mod integer;
mod mass;
mod merge;
pub(crate) mod polytope;
pub(crate) mod query;
mod segment;
mod topology;

use orr_fp::{fp, FPQuat, FPVec3, FP};
use xxhash_rust::xxh3::Xxh3;

use crate::collide::Manifold;
use crate::geom::Xf;
use crate::types::{Body, MassData, Shape, SHAPE_CAPSULE, SHAPE_HULL, SHAPE_SPHERE};
use polytope::{BoxPolytope, Edge, Face, Polytope};

pub use file::HullFileError;

/// Most vertices a hull may have.
pub const MAX_HULL_VERTICES: usize = 64;
/// Most faces a hull may have after coplanar triangles are merged. Together
/// with the vertex limit it bounds the edge pair test of two hulls.
pub const MAX_HULL_FACES: usize = 64;
/// Most vertices of one face.
pub const MAX_HULL_FACE_VERTICES: usize = 32;
/// Most points [`Hull::from_points`] accepts.
pub const MAX_HULL_INPUT_POINTS: usize = 256;
/// Largest absolute input coordinate. The mass integrals of a hull inside
/// this range fit in `i128`.
pub const MAX_HULL_COORDINATE: FP = fp!(100);
/// Least distance between a face and the vertex farthest behind it.
pub const MIN_HULL_THICKNESS: FP = fp!(0.05);

/// Contacts of any shape `a` against the hull shape `b`.
pub(crate) fn collide_with_hull(a: &Shape, transform_a: &Xf, b: &Shape, transform_b: &Xf, margin: FP, hulls: &HullSet) -> Manifold {
    if a.kind == SHAPE_SPHERE || a.kind == SHAPE_CAPSULE {
        segment::segment_hull(a, transform_a, b, transform_b, margin, hulls)
    } else {
        collide::polytopes(a, transform_a, b, transform_b, margin, hulls)
    }
}

/// Contacts of a segment grown by `radius` against the hull shape `b`.
pub(crate) fn ends_with_hull(ends: (FPVec3, FPVec3), radius: FP, b: &Shape, transform_b: &Xf, margin: FP, hulls: &HullSet) -> Manifold {
    segment::ends_hull(ends, radius, b, transform_b, margin, hulls)
}

/// True if any shape `a` and the hull shape `b` overlap or touch. A hull that
/// is not in `hulls` touches nothing.
pub(crate) fn touches_hull(a: &Shape, transform_a: &Xf, b: &Shape, transform_b: &Xf, hulls: &HullSet) -> bool {
    let Some(second) = hulls.get(b.hull) else { return false };
    match a.kind {
        SHAPE_SPHERE | SHAPE_CAPSULE => segment::segment_touches(a, transform_a, &second.view(), transform_b),
        SHAPE_HULL => hulls
            .get(a.hull)
            .is_some_and(|first| collide::polytopes_touch(&first.view(), transform_a, &second.view(), transform_b)),
        _ => collide::polytopes_touch(&BoxPolytope::new(a.half).view(), transform_a, &second.view(), transform_b),
    }
}

/// True if two boxes overlap or touch.
pub(crate) fn boxes_touch(a: &Shape, transform_a: &Xf, b: &Shape, transform_b: &Xf) -> bool {
    let (first, second) = (BoxPolytope::new(a.half), BoxPolytope::new(b.half));
    collide::polytopes_touch(&first.view(), transform_a, &second.view(), transform_b)
}

/// Why points do not make a hull.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HullError {
    /// Fewer than four input points.
    TooFewPoints,
    /// More than [`MAX_HULL_INPUT_POINTS`] input points.
    TooManyPoints,
    /// A coordinate is beyond [`MAX_HULL_COORDINATE`].
    CoordinateOutOfRange,
    /// The points span no volume (coincident, collinear or coplanar).
    Degenerate,
    /// The hull is thinner than [`MIN_HULL_THICKNESS`].
    TooThin,
    /// The hull has more than [`MAX_HULL_VERTICES`] vertices.
    TooManyVertices,
    /// The hull has more than [`MAX_HULL_FACES`] faces.
    TooManyFaces,
    /// A face has more than [`MAX_HULL_FACE_VERTICES`] vertices.
    TooManyFaceVertices,
}

impl core::fmt::Display for HullError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(match self {
            HullError::TooFewPoints => "a hull needs at least four points",
            HullError::TooManyPoints => "too many input points",
            HullError::CoordinateOutOfRange => "a coordinate is out of range",
            HullError::Degenerate => "the points span no volume",
            HullError::TooThin => "the hull is too thin",
            HullError::TooManyVertices => "the hull has too many vertices",
            HullError::TooManyFaces => "the hull has too many faces",
            HullError::TooManyFaceVertices => "a face has too many vertices",
        })
    }
}

impl std::error::Error for HullError {}

/// An immutable convex polyhedron in its own frame: the origin is the center
/// of mass and the axes are the principal axes of inertia.
#[derive(Clone, Debug, PartialEq)]
pub struct Hull {
    vertices: Vec<FPVec3>,
    faces: Vec<Face>,
    indices: Vec<u8>,
    edges: Vec<Edge>,
    half_extents: FPVec3,
    volume: FP,
    unit_inertia: FPVec3,
    origin: FPVec3,
    orientation: FPQuat,
}

impl Hull {
    /// Builds the convex hull of `points`. The result does not depend on the
    /// order of the points or on repeated points.
    pub fn from_points(points: &[FPVec3]) -> Result<Hull, HullError> {
        build::hull(points)
    }

    /// Vertices in the hull frame.
    pub fn vertices(&self) -> &[FPVec3] {
        &self.vertices
    }

    /// Number of faces.
    pub fn face_count(&self) -> usize {
        self.faces.len()
    }

    /// Outward unit normal of face `face` and the indices of its vertices,
    /// counter-clockwise seen from outside. `None` past [`Hull::face_count`].
    pub fn face(&self, face: usize) -> Option<(FPVec3, &[u8])> {
        let data = self.faces.get(face)?;
        Some((data.normal, self.view().face_indices(data)))
    }

    /// Half extents of the box around the origin that holds every vertex.
    pub fn half_extents(&self) -> FPVec3 {
        self.half_extents
    }

    /// Volume.
    pub fn volume(&self) -> FP {
        self.volume
    }

    /// Where the hull origin (center of mass) lies in the input coordinates.
    pub fn origin(&self) -> FPVec3 {
        self.origin
    }

    /// Rotation from the hull frame (principal axes) to the input axes.
    pub fn orientation(&self) -> FPQuat {
        self.orientation
    }

    /// Body position and rotation that put the input points where they would
    /// be if the input frame sat at `position` with `rotation`.
    pub fn placement(&self, position: FPVec3, rotation: FPQuat) -> (FPVec3, FPQuat) {
        (position + rotation.rotate_vec3(self.origin), rotation.hamilton_mul(self.orientation))
    }

    /// Mass and principal inertia for a uniform `density`.
    pub fn mass_data(&self, density: FP) -> MassData {
        let mass = density * self.volume;
        MassData { mass, inertia: self.unit_inertia * mass }
    }

    pub(crate) fn view(&self) -> Polytope<'_> {
        Polytope { vertices: &self.vertices, faces: &self.faces, indices: &self.indices, edges: &self.edges }
    }

    fn hash_into(&self, hasher: &mut Xxh3) {
        let mut write = |values: &[i64]| values.iter().for_each(|value| hasher.update(&value.to_le_bytes()));
        let raw = |vector: &FPVec3| [vector.x.raw(), vector.y.raw(), vector.z.raw()];
        write(&[self.vertices.len() as i64, self.faces.len() as i64]);
        for vertex in self.vertices.iter().chain([&self.half_extents, &self.unit_inertia, &self.origin]) {
            write(&raw(vertex));
        }
        let turn = self.orientation;
        write(&[self.volume, turn.x, turn.y, turn.z, turn.w].map(FP::raw));
        for face in &self.faces {
            write(&raw(&face.normal));
            write(&[face.offset.raw(), i64::from(face.count)]);
            self.view().face_indices(face).iter().for_each(|&index| write(&[i64::from(index)]));
        }
    }
}

/// The hulls a game collides with, addressed by the index in
/// [`Shape::hull`]. Build it once and share it behind an `Arc`; every peer
/// needs equal contents (see [`HullSet::content_hash`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HullSet {
    hulls: Vec<Hull>,
}

impl HullSet {
    /// A set whose index `i` is `hulls[i]`.
    pub fn new(hulls: Vec<Hull>) -> HullSet {
        HullSet { hulls }
    }

    /// The hull at `index`.
    pub fn get(&self, index: u32) -> Option<&Hull> {
        self.hulls.get(index as usize)
    }

    /// The collider shape of the hull at `index`.
    pub fn shape(&self, index: u32) -> Option<Shape> {
        let half = self.get(index)?.half_extents;
        Some(Shape { kind: SHAPE_HULL, hull: index, radius: FP::ZERO, half })
    }

    /// A dynamic body at `position` (the center of mass) with the mass and
    /// inertia of the hull at `index`.
    pub fn body(&self, position: FPVec3, index: u32, density: FP) -> Option<Body> {
        Some(Body::from_mass(position, self.get(index)?.mass_data(density)))
    }

    /// Hash of everything in the set. Fold it into the session's `build_id`
    /// so that peers with other hulls are refused at join.
    pub fn content_hash(&self) -> u64 {
        let mut hasher = Xxh3::new();
        hasher.update(&(self.hulls.len() as u64).to_le_bytes());
        self.hulls.iter().for_each(|hull| hull.hash_into(&mut hasher));
        hasher.digest()
    }
}
