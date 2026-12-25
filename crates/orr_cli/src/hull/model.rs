//! The vertex positions of a glTF model, read with `orr_model`.

use std::path::Path;

use orr_model::{animation_import, import, Error, Primitive};

use crate::CliErr;

/// Positions of all mesh nodes of the default scene, node transforms applied,
/// in the rest pose.
pub fn positions(path: &Path) -> Result<Vec<[f64; 3]>, CliErr> {
    Ok(primitives(path)?.iter().flat_map(world_positions).collect())
}

fn primitives(path: &Path) -> Result<Vec<Primitive>, CliErr> {
    let shown = path.display();
    if !path.is_file() {
        return Err(CliErr::Erp(format!("no model file '{shown}'")));
    }
    let name = path.file_name().and_then(|name| name.to_str());
    let name = name.ok_or_else(|| CliErr::Erp(format!("the name of '{shown}' is not valid Unicode")))?;
    if name.contains(['%', '#', '?']) {
        return Err(CliErr::Erp(format!("rename '{shown}': a model file name cannot contain %, # or ?")));
    }
    let folder = path.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let cannot_read = |error: Error| CliErr::Erp(format!("cannot read '{shown}': {error}"));
    let error = match import::import_path(folder, name) {
        Ok(model) => return Ok(model.source().primitives.clone()),
        Err(error) => error,
    };
    // The static importer rejects skins and animations, so report why the animated one failed.
    let is_animated = error.to_string().starts_with("static importer does not support");
    rest_pose(folder, name).map_err(|animated| cannot_read(if is_animated { animated } else { error }))
}

/// The deformed rest pose of an animated model.
fn rest_pose(folder: &Path, name: &str) -> Result<Vec<Primitive>, Error> {
    let model = animation_import::import_path(folder, name)?;
    model.deform(&model.rest_pose()?)
}

/// The vertex positions of `primitive` with its column-major transform applied.
fn world_positions(primitive: &Primitive) -> impl Iterator<Item = [f64; 3]> + '_ {
    let matrix = primitive.transform.map(|column| column.map(f64::from));
    primitive.vertices.iter().map(move |vertex| {
        let [x, y, z] = vertex.position.map(f64::from);
        std::array::from_fn(|row| matrix[0][row] * x + matrix[1][row] * y + matrix[2][row] * z + matrix[3][row])
    })
}
