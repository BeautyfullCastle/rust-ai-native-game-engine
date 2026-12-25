//! Exact integer vectors on raw `FP` values, for the hull builder.

use orr_fp::{FPVec3, FP};

pub(crate) type Point = [i64; 3];
pub(crate) type Wide = [i128; 3];

pub(crate) fn difference(a: Point, b: Point) -> Wide {
    core::array::from_fn(|axis| i128::from(a[axis]) - i128::from(b[axis]))
}

pub(crate) fn cross(a: Wide, b: Wide) -> Wide {
    core::array::from_fn(|axis| {
        let (next, last) = ((axis + 1) % 3, (axis + 2) % 3);
        a[next] * b[last] - a[last] * b[next]
    })
}

pub(crate) fn dot(a: Wide, b: Wide) -> i128 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn square_root(value: u128) -> u128 {
    if value < 2 {
        return value;
    }
    let mut root = 1u128 << (128 - value.leading_zeros()).div_ceil(2);
    loop {
        let next = (root + value / root) >> 1;
        if next >= root {
            return root;
        }
        root = next;
    }
}

/// Unit vector along a non-zero integer vector of any scale.
pub(crate) fn unit_of(vector: Wide) -> FPVec3 {
    let largest = vector.iter().map(|part| part.unsigned_abs()).max().unwrap_or(0);
    let bits = 128 - largest.leading_zeros();
    // Keep 40 significant bits, so the squared length stays exact.
    let scaled: Wide = core::array::from_fn(|axis| {
        if bits > 40 {
            vector[axis] >> (bits - 40)
        } else {
            vector[axis] << (40 - bits)
        }
    });
    let length = square_root(dot(scaled, scaled).unsigned_abs()) as i128;
    if length == 0 {
        return FPVec3::ZERO;
    }
    let part = |axis: usize| FP::from_raw(rounded_divide(scaled[axis] << 16, length) as i64);
    FPVec3::new(part(0), part(1), part(2))
}

/// `numerator / denominator` to the nearest integer, `denominator > 0`.
pub(crate) fn rounded_divide(numerator: i128, denominator: i128) -> i128 {
    (numerator + denominator / 2).div_euclid(denominator)
}

pub(crate) fn vector(point: Point) -> FPVec3 {
    FPVec3::new(FP::from_raw(point[0]), FP::from_raw(point[1]), FP::from_raw(point[2]))
}
