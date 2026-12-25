//! The hull file: the input points of one hull as integers. Loading builds
//! the hull again, so the file cannot hold an inconsistent one.
//!
//! See `docs/physics3d-convex-hull.md`.

use orr_fp::{FPVec3, FP};

use super::{Hull, HullError, MAX_HULL_INPUT_POINTS};

const MAGIC: [u8; 4] = *b"ORRH";
const VERSION: u32 = 1;
const POINT_BYTES: usize = 12;

/// Why bytes are not a hull file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HullFileError {
    /// The bytes do not start with the hull file magic.
    NotAHullFile,
    /// The file has a version this reader does not know.
    UnsupportedVersion(u32),
    /// The file ends before its last point.
    Truncated,
    /// The point count is over [`MAX_HULL_INPUT_POINTS`].
    TooManyPoints(u32),
    /// Bytes follow the last point.
    TrailingData,
    /// The points make no hull.
    Hull(HullError),
}

impl core::fmt::Display for HullFileError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            HullFileError::NotAHullFile => formatter.write_str("not a hull file"),
            HullFileError::UnsupportedVersion(version) => write!(formatter, "unsupported hull file version {version}"),
            HullFileError::Truncated => formatter.write_str("the hull file is truncated"),
            HullFileError::TooManyPoints(count) => write!(formatter, "the hull file declares {count} points"),
            HullFileError::TrailingData => formatter.write_str("the hull file has trailing data"),
            HullFileError::Hull(error) => write!(formatter, "the hull file points make no hull: {error}"),
        }
    }
}

impl std::error::Error for HullFileError {}

impl From<HullError> for HullFileError {
    fn from(error: HullError) -> Self {
        HullFileError::Hull(error)
    }
}

impl Hull {
    /// Builds the hull stored in a hull file, such as one made by `orr hull`.
    pub fn from_file_bytes(bytes: &[u8]) -> Result<Hull, HullFileError> {
        Ok(Hull::from_points(&read_points(bytes)?)?)
    }

    /// The hull file of `points`. Fails if they make no hull.
    pub fn file_bytes(points: &[FPVec3]) -> Result<Vec<u8>, HullFileError> {
        Hull::from_points(points)?;
        let mut bytes = Vec::with_capacity(MAGIC.len() + 8 + points.len() * POINT_BYTES);
        bytes.extend_from_slice(&MAGIC);
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        bytes.extend_from_slice(&(points.len() as u32).to_le_bytes());
        for part in points.iter().flat_map(|point| [point.x, point.y, point.z]) {
            // In range: `from_points` limits every coordinate to `MAX_HULL_COORDINATE`.
            bytes.extend_from_slice(&(part.raw() as i32).to_le_bytes());
        }
        Ok(bytes)
    }
}

fn read_points(bytes: &[u8]) -> Result<Vec<FPVec3>, HullFileError> {
    let rest = bytes.strip_prefix(&MAGIC).ok_or(HullFileError::NotAHullFile)?;
    let (version, rest) = read_word(rest)?;
    if version != VERSION {
        return Err(HullFileError::UnsupportedVersion(version));
    }
    let (count, rest) = read_word(rest)?;
    if count as usize > MAX_HULL_INPUT_POINTS {
        return Err(HullFileError::TooManyPoints(count));
    }
    let length = count as usize * POINT_BYTES;
    if rest.len() < length {
        return Err(HullFileError::Truncated);
    }
    if rest.len() > length {
        return Err(HullFileError::TrailingData);
    }
    Ok(rest.chunks_exact(POINT_BYTES).map(point).collect())
}

fn read_word(bytes: &[u8]) -> Result<(u32, &[u8]), HullFileError> {
    let (word, rest) = bytes.split_first_chunk::<4>().ok_or(HullFileError::Truncated)?;
    Ok((u32::from_le_bytes(*word), rest))
}

fn point(bytes: &[u8]) -> FPVec3 {
    let part = |start: usize| {
        let word = [bytes[start], bytes[start + 1], bytes[start + 2], bytes[start + 3]];
        FP::from_raw(i64::from(i32::from_le_bytes(word)))
    };
    FPVec3::new(part(0), part(4), part(8))
}
