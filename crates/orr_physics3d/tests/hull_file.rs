//! Hull files: round trip and damaged input.
#![deny(clippy::float_arithmetic)]
mod common;

use common::hulls::*;
use orr_fp::fp;
use orr_physics3d::{Hull, HullError, HullFileError};

fn cube_file() -> Vec<u8> {
    Hull::file_bytes(&box_points(v3!(0.5, 0.5, 0.5))).expect("cube file")
}

#[test]
fn a_file_gives_the_hull_of_its_points() {
    let points = random_points(7, 24, fp!(0.5));
    let bytes = Hull::file_bytes(&points).unwrap();
    assert_eq!(bytes.len(), 12 + 24 * 12);
    assert_eq!(Hull::from_file_bytes(&bytes).unwrap(), Hull::from_points(&points).unwrap());
}

#[test]
fn every_truncation_is_an_error() {
    let bytes = cube_file();
    for length in 0..bytes.len() {
        let expected = if length < 4 { HullFileError::NotAHullFile } else { HullFileError::Truncated };
        assert_eq!(Hull::from_file_bytes(&bytes[..length]).unwrap_err(), expected, "length {length}");
    }
}

#[test]
fn damaged_headers_and_points_are_errors() {
    let damaged = |at: usize, value: u32| {
        let mut bytes = cube_file();
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        Hull::from_file_bytes(&bytes).unwrap_err()
    };
    assert_eq!(damaged(0, 0), HullFileError::NotAHullFile);
    assert_eq!(damaged(4, 2), HullFileError::UnsupportedVersion(2));
    assert_eq!(damaged(8, 257), HullFileError::TooManyPoints(257));
    assert_eq!(damaged(8, u32::MAX), HullFileError::TooManyPoints(u32::MAX));
    assert_eq!(damaged(8, 9), HullFileError::Truncated);
    assert_eq!(damaged(8, 7), HullFileError::TrailingData);
    assert_eq!(damaged(12, i32::MAX as u32), HullFileError::Hull(HullError::CoordinateOutOfRange));
    let mut longer = cube_file();
    longer.push(0);
    assert_eq!(Hull::from_file_bytes(&longer).unwrap_err(), HullFileError::TrailingData);
}

#[test]
fn points_that_make_no_hull_get_no_file() {
    let flat = box_points(v3!(1, 0, 1));
    assert_eq!(Hull::file_bytes(&flat).unwrap_err(), HullFileError::Hull(HullError::Degenerate));
}
