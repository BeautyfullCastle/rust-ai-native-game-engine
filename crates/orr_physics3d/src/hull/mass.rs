//! Volume, center of mass and principal axes of a closed polyhedron, and the
//! change to the frame they define. All integrals are exact `i128` sums over
//! the tetrahedra under the triangle fans of the faces.

use orr_fp::{FPQuat, FPVec3, FP};

use super::build::Loop;
use super::integer::{cross, difference, dot, rounded_divide, square_root, vector, Point, Wide};
use super::HullError;

/// One in the Q30 format of the rotation.
const ONE: i64 = 1 << 30;
const SWEEPS: u32 = 16;
/// An off-diagonal moment this far (in bits) below the largest one is zero,
/// so rounding noise does not turn a symmetric hull.
const NEGLIGIBLE_BITS: u32 = 14;

type Matrix = [[i128; 3]; 3];

/// A polyhedron in its principal frame.
pub(super) struct Solid {
    pub(super) points: Vec<Point>,
    pub(super) loops: Vec<Loop>,
    pub(super) volume: FP,
    pub(super) unit_inertia: FPVec3,
    pub(super) origin: FPVec3,
    pub(super) orientation: FPQuat,
}

/// Calls `visit` for every fan triangle with its corners relative to
/// `origin` and six times its tetrahedron volume.
fn tetrahedra(points: &[Point], loops: &[Loop], origin: Point, mut visit: impl FnMut([Wide; 3], i128)) {
    for boundary in loops {
        for pair in boundary[1..].windows(2) {
            let corners = [boundary[0], pair[0], pair[1]].map(|i| difference(points[i], origin));
            visit(corners, dot(corners[0], cross(corners[1], corners[2])));
        }
    }
}

fn center_of_mass(points: &[Point], loops: &[Loop]) -> Result<(Point, i128), HullError> {
    let reference = points[loops[0][0]];
    let (mut six_volumes, mut moment) = (0i128, [0i128; 3]);
    tetrahedra(points, loops, reference, |corners, volume| {
        six_volumes += volume;
        for axis in 0..3 {
            moment[axis] += volume * (corners[0][axis] + corners[1][axis] + corners[2][axis]);
        }
    });
    if six_volumes <= 0 {
        return Err(HullError::Degenerate);
    }
    let center = core::array::from_fn(|axis| reference[axis] + rounded_divide(moment[axis], 4 * six_volumes) as i64);
    Ok((center, six_volumes))
}

/// Second moments per unit volume about `center`, raw Q32.
fn second_moments(points: &[Point], loops: &[Loop], center: Point, six_volumes: i128) -> Matrix {
    let mut sum = [[0i128; 3]; 3];
    tetrahedra(points, loops, center, |corners, volume| {
        let total: Wide = core::array::from_fn(|axis| corners.iter().map(|corner| corner[axis]).sum());
        for row in 0..3 {
            for column in 0..3 {
                let squares: i128 = corners.iter().map(|corner| corner[row] * corner[column]).sum();
                sum[row][column] += volume * (squares + total[row] * total[column]);
            }
        }
    });
    sum.map(|row| row.map(|value| rounded_divide(value, 20 * six_volumes)))
}

/// One Jacobi rotation that zeroes `moments[p][q]`.
fn rotate(moments: &mut Matrix, axes: &mut Matrix, p: usize, q: usize) {
    let spread = moments[q][q] - moments[p][p];
    let twice = 2 * moments[p][q];
    let reach = spread.abs() + square_root((spread * spread + twice * twice) as u128) as i128;
    let signed = if spread < 0 { -twice } else { twice };
    let one = i128::from(ONE);
    let tangent = rounded_divide(signed * one, reach);
    let cosine = rounded_divide(one * one, square_root((one * one + tangent * tangent) as u128) as i128);
    let sine = rounded_divide(tangent * cosine, one);
    let turn = |a: i128, b: i128| (rounded_divide(cosine * a - sine * b, one), rounded_divide(sine * a + cosine * b, one));
    let shift = rounded_divide(tangent * moments[p][q], one);
    moments[p][p] -= shift;
    moments[q][q] += shift;
    moments[p][q] = 0;
    moments[q][p] = 0;
    let other = 3 - p - q;
    let (with_p, with_q) = turn(moments[other][p], moments[other][q]);
    (moments[other][p], moments[p][other]) = (with_p, with_p);
    (moments[other][q], moments[q][other]) = (with_q, with_q);
    for row in axes.iter_mut() {
        (row[p], row[q]) = turn(row[p], row[q]);
    }
}

/// Diagonalizes `moments` and returns the eigenvectors as columns in Q30.
fn principal_axes(moments: &mut Matrix) -> Matrix {
    let one = i128::from(ONE);
    let mut axes = [[one, 0, 0], [0, one, 0], [0, 0, one]];
    for _ in 0..SWEEPS {
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            let largest = (0..3).map(|i| moments[i][i].abs()).max().unwrap_or(0);
            if moments[p][q].abs() > largest >> NEGLIGIBLE_BITS {
                rotate(moments, &mut axes, p, q);
            }
        }
    }
    axes
}

/// Quaternion of a Q30 rotation matrix (Shepperd).
fn quaternion(matrix: Matrix) -> FPQuat {
    let one = i128::from(ONE);
    let trace = matrix[0][0] + matrix[1][1] + matrix[2][2];
    let mut q = [0i128; 4];
    let largest = if trace > 0 { 3 } else { (1..3).fold(0, |best, i| if matrix[i][i] > matrix[best][best] { i } else { best }) };
    let inner = if largest == 3 { one + trace } else { one + 2 * matrix[largest][largest] - trace };
    let root = square_root((inner.max(1) * one) as u128) as i128;
    let part = |value: i128| rounded_divide(value * one, 2 * root);
    q[largest] = root / 2;
    if largest == 3 {
        q[0] = part(matrix[2][1] - matrix[1][2]);
        q[1] = part(matrix[0][2] - matrix[2][0]);
        q[2] = part(matrix[1][0] - matrix[0][1]);
    } else {
        let (next, last) = ((largest + 1) % 3, (largest + 2) % 3);
        q[next] = part(matrix[next][largest] + matrix[largest][next]);
        q[last] = part(matrix[last][largest] + matrix[largest][last]);
        q[3] = part(matrix[last][next] - matrix[next][last]);
    }
    let [x, y, z, w] = q.map(|value| FP::from_raw(rounded_divide(value, one >> 16) as i64));
    FPQuat::new(x, y, z, w)
}

/// Moves the polyhedron to its center of mass and principal axes.
pub(super) fn principal_frame(points: &[Point], loops: &[Loop]) -> Result<Solid, HullError> {
    let (center, six_volumes) = center_of_mass(points, loops)?;
    let mut moments = second_moments(points, loops, center, six_volumes);
    let axes = principal_axes(&mut moments);
    let local: Vec<Point> = points
        .iter()
        .map(|&point| {
            let offset = difference(point, center);
            core::array::from_fn(|column| {
                let turned: i128 = (0..3).map(|row| axes[row][column] * offset[row]).sum();
                rounded_divide(turned, i128::from(ONE)) as i64
            })
        })
        .collect();
    let inertia = |a: usize, b: usize| FP::from_raw(rounded_divide(moments[a][a] + moments[b][b], 1 << 16) as i64);
    Ok(Solid {
        points: local,
        loops: loops.to_vec(),
        volume: FP::from_raw(rounded_divide(six_volumes, 6 << 32) as i64),
        unit_inertia: FPVec3::new(inertia(1, 2), inertia(0, 2), inertia(0, 1)),
        origin: vector(center),
        orientation: quaternion(axes),
    })
}
