//! `orr hull`: makes a hull file from a glTF model. Needs no running host.
//!
//! Floats are fine here: this is an authoring tool and the file holds integers.
//! See `docs/physics3d-convex-hull.md`.
#![allow(clippy::float_arithmetic)]

mod model;
mod reduce;

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;

use orr_fp::{FPVec3, FP};
use orr_physics3d::{Hull, HullError, MAX_HULL_COORDINATE, MAX_HULL_FACES};
use serde_json::json;

use crate::{args, out, CliErr};

/// 500 settled round hulls of this size take about half a 60 Hz tick.
const DEFAULT_FACES: usize = 32;
const MIN_FACES: usize = 8;

pub fn run(rest: &[String], as_json: bool) -> Result<(), CliErr> {
    let parsed = args::parse(rest, &[("--out", true), ("--scale", true), ("--faces", true)], false)?;
    let [source] = parsed.pos.as_slice() else {
        return Err(CliErr::Usage("hull needs exactly one model file".into()));
    };
    let target = parsed.get("--out").filter(|path| !path.is_empty()).ok_or_else(|| CliErr::Usage("hull needs --out <file>".into()))?;
    let scale = parse_scale(parsed.get("--scale"))?;
    let max_faces = parse_faces(parsed.get("--faces"))?;
    let model::Shape { positions, notes } = model::positions(Path::new(source))?;
    let points = quantize(&positions, scale)?;
    let reduced = reduce::reduce(&points, max_faces).map_err(|error| no_hull(source, error))?;
    let bytes = Hull::file_bytes(&reduced.points).map_err(|error| CliErr::Erp(error.to_string()))?;
    write_new(Path::new(target), &bytes)?;
    report(&Report { source, target, model_points: points.len(), file_bytes: bytes.len(), reduced, notes }, as_json);
    Ok(())
}

fn parse_scale(given: Option<&str>) -> Result<f64, CliErr> {
    let Some(text) = given else { return Ok(1.0) };
    text.parse()
        .ok()
        .filter(|scale: &f64| scale.is_finite() && *scale > 0.0)
        .ok_or_else(|| CliErr::Usage(format!("--scale needs a positive number, got '{text}'")))
}

fn parse_faces(given: Option<&str>) -> Result<usize, CliErr> {
    let Some(text) = given else { return Ok(DEFAULT_FACES) };
    text.parse()
        .ok()
        .filter(|faces| (MIN_FACES..=MAX_HULL_FACES).contains(faces))
        .ok_or_else(|| CliErr::Usage(format!("--faces needs a number from {MIN_FACES} to {MAX_HULL_FACES}, got '{text}'")))
}

/// The scaled positions as `FP`, sorted and without repeats.
fn quantize(positions: &[[f64; 3]], scale: f64) -> Result<Vec<FPVec3>, CliErr> {
    let limit = MAX_HULL_COORDINATE.raw() as f64;
    let mut raw = Vec::with_capacity(positions.len());
    for position in positions {
        let scaled = position.map(|part| (part * scale * FP::SCALE as f64).round());
        if scaled.iter().any(|part| !part.is_finite() || part.abs() > limit) {
            return Err(CliErr::Erp(format!(
                "coordinate out of range: a point is farther than {MAX_HULL_COORDINATE} units from the model origin on one axis. Use --scale"
            )));
        }
        raw.push(scaled.map(|part| part as i64));
    }
    raw.sort_unstable();
    raw.dedup();
    Ok(raw.into_iter().map(|[x, y, z]| FPVec3::new(FP::from_raw(x), FP::from_raw(y), FP::from_raw(z))).collect())
}

fn no_hull(source: &str, error: HullError) -> CliErr {
    CliErr::Erp(match error {
        HullError::TooFewPoints | HullError::Degenerate | HullError::TooThin => {
            format!("'{source}' is flat or too small for a hull (thickness at least 0.05 units): {error}. A larger --scale may help")
        }
        HullError::TooManyFaces => format!("'{source}' needs more faces than allowed. Use a larger --faces (at most {MAX_HULL_FACES})"),
        _ => format!("'{source}' makes no hull: {error}"),
    })
}

/// Writes `bytes` to a file that must not exist yet.
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), CliErr> {
    let cannot = |error: std::io::Error| {
        CliErr::Erp(match error.kind() {
            ErrorKind::AlreadyExists => format!("'{}' already exists; nothing is overwritten", path.display()),
            _ => format!("cannot write '{}': {error}", path.display()),
        })
    };
    create_new(path, |file| file.write_all(bytes)).map_err(cannot)
}

/// Creates `path` and fills it with `write`; a failed write leaves no file.
fn create_new(path: &Path, write: impl FnOnce(&mut File) -> std::io::Result<()>) -> std::io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let written = write(&mut file);
    drop(file);
    if written.is_err() {
        // The write error is the one to report, so a failed removal is not.
        let _ = std::fs::remove_file(path);
    }
    written
}

struct Report<'a> {
    source: &'a str,
    target: &'a str,
    model_points: usize,
    file_bytes: usize,
    reduced: reduce::Reduced,
    notes: Vec<String>,
}

fn report(report: &Report, as_json: bool) {
    let hull = &report.reduced.hull;
    let (vertices, faces) = (hull.vertices().len(), hull.face_count());
    let volume = hull.volume().raw() as f64 / FP::SCALE as f64;
    let (size, shrink, points) = (report.reduced.size, report.reduced.shrink, report.reduced.points.len());
    if as_json {
        out(&json!({
            "model": report.source, "file": report.target, "bytes": report.file_bytes,
            "model_points": report.model_points, "file_points": points,
            "vertices": vertices, "faces": faces, "volume": volume, "size": size, "shrink": shrink, "notes": report.notes,
        })
        .to_string());
        return;
    }
    out(&format!(
        "wrote {} ({} bytes, {points} points)\n\
         hull: {vertices} vertices, {faces} faces, volume {volume:.4}\n\
         size: {:.4} x {:.4} x {:.4}\n\
         shrink: a model point is at most {shrink:.4} units outside the hull ({} model points)",
        report.target, report.file_bytes, size[0], size[1], size[2], report.model_points
    ));
    for note in &report.notes {
        out(&format!("note: {note}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_write_leaves_no_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("half.hull");
        let error = create_new(&path, |file| {
            file.write_all(b"part")?;
            Err(std::io::Error::other("disk full"))
        });
        assert_eq!(error.unwrap_err().to_string(), "disk full");
        assert!(!path.exists());
        write_new(&path, b"whole").unwrap();
        assert!(write_new(&path, b"again").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"whole");
    }
}
