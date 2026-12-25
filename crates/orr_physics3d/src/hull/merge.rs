//! Joins neighbouring faces of the exact hull that are one plane up to the
//! rounding of the input, so a face has its whole polygon.

use orr_fp::FPVec3;

use super::build::{has_edge, Loop};
use super::integer::{cross, difference, unit_of, Point, Wide};

/// A vertex this close to a plane (raw units) lies on it.
const COPLANAR_RAW: i64 = 64;

/// Twice the area of a polygon as a vector along its normal.
pub(crate) fn area_vector(points: &[Point], boundary: &[usize]) -> Wide {
    let origin = points[boundary[0]];
    let mut sum = [0i128; 3];
    for pair in boundary[1..].windows(2) {
        let part = cross(difference(points[pair[0]], origin), difference(points[pair[1]], origin));
        sum = core::array::from_fn(|axis| sum[axis] + part[axis]);
    }
    sum
}

/// The faces with each group of coplanar neighbours replaced by its outline.
pub(super) fn coplanar(points: &[Point], faces: &[Loop]) -> Vec<Loop> {
    let areas: Vec<Wide> = faces.iter().map(|face| area_vector(points, face)).collect();
    // Largest faces seed the groups, so slivers join a well defined plane.
    let mut seeds: Vec<usize> = (0..faces.len()).collect();
    seeds.sort_by_key(|&i| (-areas[i].iter().map(|part| part.abs()).sum::<i128>(), i));
    let mut taken = vec![false; faces.len()];
    let mut merged = Vec::new();
    for seed in seeds {
        if taken[seed] {
            continue;
        }
        let group = grow(points, faces, &areas, &mut taken, seed);
        match outline(faces, &group) {
            Some(boundary) => merged.push(boundary),
            None => merged.extend(group.iter().map(|&i| faces[i].clone())),
        }
    }
    merged
}

fn grow(points: &[Point], faces: &[Loop], areas: &[Wide], taken: &mut [bool], seed: usize) -> Vec<usize> {
    let normal = unit_of(areas[seed]);
    let origin = points[faces[seed][0]];
    let mut group = vec![seed];
    taken[seed] = true;
    let mut next = 0;
    while next < group.len() {
        let boundary = &faces[group[next]];
        for (other, face) in faces.iter().enumerate() {
            if !taken[other]
                && shares_edge(boundary, face)
                && normal.dot(unit_of(areas[other])) > orr_fp::FP::ZERO
                && face.iter().all(|&i| near_plane(normal, origin, points[i]))
            {
                taken[other] = true;
                group.push(other);
            }
        }
        next += 1;
    }
    group
}

fn near_plane(normal: FPVec3, origin: Point, point: Point) -> bool {
    let offset = difference(point, origin);
    let height = [normal.x, normal.y, normal.z].iter().zip(offset).map(|(n, d)| i128::from(n.raw()) * d).sum::<i128>();
    height.abs() <= i128::from(COPLANAR_RAW) << 16
}

fn shares_edge(a: &[usize], b: &[usize]) -> bool {
    (0..a.len()).any(|i| has_edge(b, a[(i + 1) % a.len()], a[i]))
}

/// The boundary of a group as one loop, or `None` if it is not a disc.
fn outline(faces: &[Loop], group: &[usize]) -> Option<Loop> {
    let mut edges: Vec<(usize, usize)> = Vec::new();
    for &face in group {
        let boundary = &faces[face];
        for (i, &from) in boundary.iter().enumerate() {
            let to = boundary[(i + 1) % boundary.len()];
            if !group.iter().any(|&other| has_edge(&faces[other], to, from)) {
                edges.push((from, to));
            }
        }
    }
    edges.sort_unstable();
    if edges.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return None;
    }
    let start = edges.first()?.0;
    let mut boundary = vec![start];
    let mut current = edges[0].1;
    while current != start && boundary.len() < edges.len() {
        boundary.push(current);
        current = edges[edges.binary_search_by_key(&current, |edge| edge.0).ok()?].1;
    }
    (current == start && boundary.len() == edges.len()).then_some(boundary)
}
