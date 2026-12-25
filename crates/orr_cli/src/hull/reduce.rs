//! Picks the few model points whose hull fits the limits of a collider.
//! The result depends only on the sorted input points.

mod surface;

use orr_fp::{FPVec3, FP};
use orr_physics3d::{Hull, HullError};

/// Points this close outside the hull are on it (about twice the weld distance).
const ON_HULL: f64 = 0.002;

pub struct Reduced {
    /// The points of the hull file.
    pub points: Vec<FPVec3>,
    pub hull: Hull,
    /// Extent of `points` along the model axes.
    pub size: [f64; 3],
    /// Largest distance from a model point to the hull.
    pub shrink: f64,
}

/// Starts from a few extreme points, then adds the point farthest outside the
/// hull while the hull has at most `max_faces` faces and stays within its limits.
pub fn reduce(points: &[FPVec3], max_faces: usize) -> Result<Reduced, HullError> {
    let (mut chosen, mut hull) = seed(points)?;
    if hull.face_count() > max_faces {
        return Err(HullError::TooManyFaces);
    }
    let (mut farthest, mut shrink) = farthest_point(&hull, points);
    while shrink > ON_HULL && !chosen.contains(&farthest) {
        chosen.push(farthest);
        match Hull::from_points(&chosen) {
            Ok(larger) if larger.face_count() <= max_faces => hull = larger,
            _ => {
                chosen.pop();
                break;
            }
        }
        (farthest, shrink) = farthest_point(&hull, points);
    }
    Ok(Reduced { size: size(&chosen), points: chosen, hull, shrink })
}

/// The first extreme points that make a hull, and that hull.
fn seed(points: &[FPVec3]) -> Result<(Vec<FPVec3>, Hull), HullError> {
    let mut chosen = Vec::new();
    let mut error = HullError::TooFewPoints;
    for point in extremes(points) {
        chosen.push(point);
        match Hull::from_points(&chosen) {
            Ok(hull) => return Ok((chosen, hull)),
            Err(flat) => error = flat,
        }
    }
    Err(error)
}

/// The points farthest along the directions to the faces, edges and corners of
/// a cube, opposite directions one after the other.
fn extremes(points: &[FPVec3]) -> Vec<FPVec3> {
    let mut found: Vec<FPVec3> = Vec::new();
    // Even indices first: neighbouring directions often give points in one plane.
    let order = (0..14).step_by(2).chain((1..14).step_by(2));
    for index in order.flat_map(|index| [index, 26 - index]) {
        let direction = [index % 3 - 1, index / 3 % 3 - 1, index / 9 - 1];
        if direction == [0; 3] {
            continue;
        }
        let along = |point: &&FPVec3| {
            let parts = [point.x, point.y, point.z].map(FP::raw);
            (0..3).map(|axis| parts[axis] * i64::from(direction[axis])).sum::<i64>()
        };
        if let Some(&point) = points.iter().max_by_key(along) {
            if !found.contains(&point) {
                found.push(point);
            }
        }
    }
    found
}

fn size(points: &[FPVec3]) -> [f64; 3] {
    let extent = |part: fn(&FPVec3) -> FP| {
        let raw = || points.iter().map(|point| part(point).raw());
        (raw().max().unwrap_or(0) - raw().min().unwrap_or(0)) as f64 / FP::SCALE as f64
    };
    [extent(|point| point.x), extent(|point| point.y), extent(|point| point.z)]
}

/// The first of the points farthest outside `hull`, and its distance.
fn farthest_point(hull: &Hull, points: &[FPVec3]) -> (FPVec3, f64) {
    let surface = surface::Surface::of(hull);
    let mut farthest = (FPVec3::ZERO, 0.0);
    for &point in points {
        let distance = surface.distance(point);
        if distance > farthest.1 {
            farthest = (point, distance);
        }
    }
    farthest
}
