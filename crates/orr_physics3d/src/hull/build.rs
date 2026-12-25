//! Points to hull. The exact hull is wrapped face by face with integer
//! predicates, so no tolerance decides convexity.

use orr_fp::{FPVec3, FP};

use super::integer::{cross, difference, dot, Point, Wide};
use super::{mass, merge, topology, Hull, HullError, MAX_HULL_COORDINATE, MAX_HULL_INPUT_POINTS};

/// Points closer than this on every axis (raw units) are one point.
const WELD_RAW: i64 = 64;

/// Indices into the welded points, counter-clockwise seen from outside.
pub(crate) type Loop = Vec<usize>;

/// A face plane: outward normal (not unit) and a point on it.
#[derive(Clone, Copy)]
struct Plane {
    normal: Wide,
    origin: Point,
}

impl Plane {
    fn height(&self, point: Point) -> i128 {
        dot(self.normal, difference(point, self.origin))
    }
}

pub(super) fn hull(input: &[FPVec3]) -> Result<Hull, HullError> {
    let points = weld(input)?;
    let exact = wrap(&points)?;
    let loops = merge::coplanar(&points, &exact);
    let solid = mass::principal_frame(&points, &loops)?;
    topology::assemble(solid)
}

/// Validates the input and returns it sorted, without near duplicates.
fn weld(input: &[FPVec3]) -> Result<Vec<Point>, HullError> {
    if input.len() < 4 {
        return Err(HullError::TooFewPoints);
    }
    if input.len() > MAX_HULL_INPUT_POINTS {
        return Err(HullError::TooManyPoints);
    }
    let range = -MAX_HULL_COORDINATE..=MAX_HULL_COORDINATE;
    if !input.iter().all(|p| [p.x, p.y, p.z].iter().all(|part: &FP| range.contains(part))) {
        return Err(HullError::CoordinateOutOfRange);
    }
    let mut sorted: Vec<Point> = input.iter().map(|p| [p.x.raw(), p.y.raw(), p.z.raw()]).collect();
    sorted.sort_unstable();
    let mut kept: Vec<Point> = Vec::with_capacity(sorted.len());
    for point in sorted {
        let near = |other: &Point| (0..3).all(|axis| (point[axis] - other[axis]).abs() <= WELD_RAW);
        if !kept.iter().any(near) {
            kept.push(point);
        }
    }
    if kept.len() < 4 {
        return Err(HullError::Degenerate);
    }
    Ok(kept)
}

/// Every face of the exact hull, found by walking across the edges.
fn wrap(points: &[Point]) -> Result<Vec<Loop>, HullError> {
    let first = first_plane(points).ok_or(HullError::Degenerate)?;
    let mut faces = vec![(polygon(points, &first), first)];
    let mut next = 0;
    while next < faces.len() {
        let (boundary, plane) = faces[next].clone();
        for (corner, &from) in boundary.iter().enumerate() {
            let to = boundary[(corner + 1) % boundary.len()];
            if faces.iter().any(|(other, _)| has_edge(other, to, from)) {
                continue;
            }
            let neighbour = turn_over(points, &plane, from, to).ok_or(HullError::Degenerate)?;
            // A closed hull has fewer than two faces per point.
            if faces.len() > 2 * points.len() {
                return Err(HullError::Degenerate);
            }
            faces.push((polygon(points, &neighbour), neighbour));
        }
        next += 1;
    }
    Ok(faces.into_iter().map(|(boundary, _)| boundary).collect())
}

pub(crate) fn has_edge(boundary: &[usize], from: usize, to: usize) -> bool {
    (0..boundary.len()).any(|i| boundary[i] == from && boundary[(i + 1) % boundary.len()] == to)
}

/// A supporting plane through the first point, which is a hull vertex.
fn first_plane(points: &[Point]) -> Option<Plane> {
    let origin = points[0];
    for second in 1..points.len() {
        for third in second + 1..points.len() {
            let normal = cross(difference(points[second], origin), difference(points[third], origin));
            if normal == [0; 3] {
                continue;
            }
            let plane = Plane { normal, origin };
            if let Some(outward) = supporting(points, plane) {
                return Some(outward);
            }
        }
    }
    None
}

/// `plane` turned outward, if all points lie on one side and some off it.
fn supporting(points: &[Point], plane: Plane) -> Option<Plane> {
    let (mut above, mut below) = (false, false);
    for &point in points {
        let height = plane.height(point);
        above |= height > 0;
        below |= height < 0;
        if above && below {
            return None;
        }
    }
    match (above, below) {
        (false, true) => Some(plane),
        (true, false) => Some(Plane { normal: plane.normal.map(|part| -part), ..plane }),
        _ => None,
    }
}

/// The face across the edge `from -> to` of the face on `plane`.
fn turn_over(points: &[Point], plane: &Plane, from: usize, to: usize) -> Option<Plane> {
    let origin = points[to];
    let along = difference(points[from], origin);
    let through = |point: Point| Plane { normal: cross(along, difference(point, origin)), origin };
    let mut best: Option<Plane> = None;
    for &point in points.iter().filter(|&&point| plane.height(point) < 0) {
        if best.is_none_or(|current| current.height(point) > 0) {
            best = Some(through(point));
        }
    }
    best
}

/// Convex polygon of the points on `plane`; collinear points are dropped.
fn polygon(points: &[Point], plane: &Plane) -> Loop {
    let on_plane: Vec<usize> = (0..points.len()).filter(|&i| plane.height(points[i]) == 0).collect();
    let mut boundary = vec![on_plane[0]];
    while boundary.len() <= on_plane.len() {
        let current = points[boundary[boundary.len() - 1]];
        let mut best = on_plane[usize::from(on_plane[0] == boundary[boundary.len() - 1])];
        for &candidate in &on_plane {
            if points[candidate] == current {
                continue;
            }
            let towards_best = difference(points[best], current);
            let towards = difference(points[candidate], current);
            let turn = dot(cross(towards_best, towards), plane.normal);
            // Right of the current choice, or farther on the same line.
            if turn < 0 || (turn == 0 && dot(towards, towards) > dot(towards_best, towards_best)) {
                best = candidate;
            }
        }
        if best == boundary[0] {
            break;
        }
        boundary.push(best);
    }
    boundary
}
