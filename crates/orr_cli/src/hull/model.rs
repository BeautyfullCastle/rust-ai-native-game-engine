//! The vertex positions of a glTF model, read with `orr_model`.

use std::path::Path;

use orr_model::import::geometry::{self, GeometryPrimitive};

use crate::CliErr;

pub struct Shape {
    pub positions: Vec<[f64; 3]>,
    /// What changed how the shape was read.
    pub notes: Vec<String>,
}

/// Positions of all mesh nodes of the default scene, node transforms applied,
/// in the rest pose.
pub fn positions(path: &Path) -> Result<Shape, CliErr> {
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
    let model = geometry::read_path(folder, name).map_err(|error| CliErr::Erp(format!("cannot read '{shown}': {error}")))?;
    Ok(Shape {
        positions: model.primitives.iter().flat_map(world_positions).collect(),
        notes: model.notes.iter().filter(|note| note.affects_shape()).map(ToString::to_string).collect(),
    })
}

/// The positions of `primitive` with its column-major transform applied.
fn world_positions(primitive: &GeometryPrimitive) -> impl Iterator<Item = [f64; 3]> + '_ {
    let matrix = primitive.transform.map(|column| column.map(f64::from));
    primitive.positions.iter().map(move |position| {
        let [x, y, z] = position.map(f64::from);
        std::array::from_fn(|row| matrix[0][row] * x + matrix[1][row] * y + matrix[2][row] * z + matrix[3][row])
    })
}
