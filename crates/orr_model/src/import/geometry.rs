//! Positions only, for tools that need the shape and no material. No image is
//! read; normals and UVs may be absent.
use super::sanitize::{sanitize, Target};
use super::{
    at, validate_values, import_path_with, load_document, node_graph, ImportNote, Item, Loaded, PrimitiveDef,
};
use crate::*;
use std::path::Path;

mod skin;

// The limit of the animation importer, which is behind a feature.
const MAX_TARGETS: usize = 8;

/// The positions of one primitive as a node of the default scene places it.
#[derive(Clone, Debug, PartialEq)]
pub struct GeometryPrimitive {
    pub positions: Vec<[f32; 3]>,
    /// Column-major local-to-world transform. Identity for a skinned primitive,
    /// whose positions are already in the rest pose.
    pub transform: [[f32; 4]; 4],
}

#[derive(Clone, Debug)]
pub struct Geometry {
    pub primitives: Vec<GeometryPrimitive>,
    pub notes: Vec<ImportNote>,
}

/// [`read_with_resolver`] with the containment rules of [`super::import_path`].
pub fn read_path(root: &Path, asset_id: &str) -> Result<Geometry, Error> {
    import_path_with(root, asset_id, |id, bytes, resolve| read_with_resolver(id, bytes, resolve))
}

/// Reads the default scene. The resolver is asked for buffers only.
pub fn read_with_resolver(
    asset_id: &str,
    bytes: &[u8],
    resolver: impl FnMut(&str) -> Result<Vec<u8>, Error>,
) -> Result<Geometry, Error> {
    let mut notes = Vec::new();
    let Loaded { doc, buffers, .. } = load_document(asset_id, bytes, resolver, true, |json| {
        let sanitized = sanitize(json, Target::Geometry)?;
        notes = sanitized.notes;
        Ok((sanitized.document, None))
    })?;
    admit_source(&doc, &buffers)?;
    let (parents, locals) = node_graph(&doc)?;
    let global = global_matrices(&doc, &parents, &locals);
    let order = scene_nodes(&doc, &global)?;
    let mut active = vec![false; doc.nodes.len()];
    for &i in &order {
        active[i] = true;
    }
    let mut skins = skin::Skins::read(&doc, &buffers, &active)?;
    let mut primitives = Vec::new();
    let (mut vertices, mut indices) = (0usize, 0usize);
    for i in order {
        let node = &doc.nodes[i];
        let Some(mesh_index) = node.mesh else { continue };
        let mesh = &doc.meshes[mesh_index];
        if node.skin.is_some() {
            notes.push(ImportNote::SkinRestPose { node: Item { index: i, name: node._name.as_deref().map(super::notes::short) } });
        }
        for primitive in &mesh.primitives {
            vertices = vertices.saturating_add(doc.accessors[primitive.attributes["POSITION"]].count);
            indices = indices.saturating_add(super::primitive_index_count(&doc, primitive));
            if vertices > MAX_VERTICES || indices > MAX_INDICES || primitives.len() >= MAX_PRIMITIVES {
                return Err(invalid("expanded geometry budget exceeded"));
            }
            let weights = node.weights.as_deref().or(mesh.weights.as_deref());
            let mut positions = morphed(&doc, &buffers, primitive, weights)?;
            let transform = match node.skin {
                Some(index) => {
                    skins.deform(&doc, &buffers, primitive, index, &global, &mut positions)?;
                    IDENTITY
                }
                None => global[i],
            };
            limit_positions(&positions, transform)?;
            primitives.push(GeometryPrimitive { positions, transform });
        }
    }
    if primitives.is_empty() {
        return Err(invalid("no mesh in the default scene"));
    }
    Ok(Geometry { primitives, notes })
}

fn multiply(a: [[f32; 4]; 4], b: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
    std::array::from_fn(|c| std::array::from_fn(|r| (0..4).map(|k| a[k][r] * b[c][k]).sum()))
}

fn global_matrices(doc: &super::Document, parents: &[u32], locals: &[[[f32; 4]; 4]]) -> Vec<[[f32; 4]; 4]> {
    let mut global = locals.to_vec();
    // Root first, so a parent's matrix is final before its children use it.
    let mut pending: Vec<usize> = (0..doc.nodes.len()).filter(|&i| parents[i] == 0).collect();
    while let Some(i) = pending.pop() {
        for &child in &doc.nodes[i].children {
            global[child] = multiply(global[i], locals[child]);
            pending.push(child);
        }
    }
    global
}

/// The nodes of the default scene in the order of the strict importer.
fn scene_nodes(doc: &super::Document, global: &[[[f32; 4]; 4]]) -> Result<Vec<usize>, Error> {
    let scene = at(&doc.scenes, doc.scene.unwrap_or(0), "default scene")?;
    let mut order = Vec::new();
    let mut pending: Vec<usize> = scene.nodes.iter().rev().copied().collect();
    while let Some(i) = pending.pop() {
        normal_matrix(global[i])?;
        order.push(i);
        pending.extend(doc.nodes[i].children.iter().rev());
    }
    Ok(order)
}

/// Admits every source primitive, used by the scene or not.
fn admit_source(doc: &super::Document, buffers: &[Vec<u8>]) -> Result<(), Error> {
    let (mut count, mut vertices, mut indices) = (0usize, 0usize, 0usize);
    for mesh in &doc.meshes {
        count = count.saturating_add(mesh.primitives.len());
        if mesh.primitives.is_empty() || count > MAX_PRIMITIVES {
            return Err(invalid("primitive budget exceeded"));
        }
        for p in &mesh.primitives {
            if !matches!(p.mode.unwrap_or(4), 4..=6) {
                return Err(invalid("points and lines are not supported, only triangles"));
            }
            let position = p.attributes.get("POSITION").ok_or_else(|| invalid("primitive without POSITION"))?;
            let position = at(&doc.accessors, *position, "POSITION")?;
            if position.component_type != 5126 || position.normalized || position.kind != "VEC3" {
                return Err(invalid("POSITION must be f32 VEC3"));
            }
            if let Some(index) = p.indices {
                let a = at(&doc.accessors, index, "indices")?;
                if a.kind != "SCALAR"
                    || !matches!(a.component_type, 5121 | 5123 | 5125)
                    || a.normalized
                    || doc.buffer_views[a.view_index()].byte_stride.is_some()
                {
                    return Err(invalid("invalid triangle indices"));
                }
            }
            vertices = vertices.saturating_add(position.count);
            indices = indices.saturating_add(super::primitive_index_count(doc, p));
            if vertices > MAX_VERTICES || indices > MAX_INDICES {
                return Err(invalid("source geometry aggregate budget exceeded"));
            }
            validate_values(doc, buffers, p)?;
        }
    }
    Ok(())
}

/// Base positions plus the morph offsets at `weights`.
fn morphed(
    doc: &super::Document,
    buffers: &[Vec<u8>],
    primitive: &PrimitiveDef,
    weights: Option<&[f32]>,
) -> Result<Vec<[f32; 3]>, Error> {
    let base = &doc.accessors[primitive.attributes["POSITION"]];
    let mut positions: Vec<[f32; 3]> = (0..base.count).map(|i| base.floats(doc, buffers, i)).collect();
    let targets = primitive.targets.as_deref().unwrap_or_default();
    let Some(weights) = weights else { return Ok(positions) };
    if weights.len() != targets.len() || targets.len() > MAX_TARGETS || !weights.iter().all(|w| w.is_finite()) {
        return Err(invalid("morph weights need one finite value per target, at most 8"));
    }
    for (target, &weight) in targets.iter().zip(weights).filter(|(_, &w)| w != 0.0) {
        let Some(&index) = target.get("POSITION") else { continue };
        let offsets = at(&doc.accessors, index, "morph target")?;
        if offsets.component_type != 5126 || offsets.normalized || offsets.kind != "VEC3" || offsets.count != base.count {
            return Err(invalid("morph target offsets must be f32 VEC3, one per vertex"));
        }
        for (i, position) in positions.iter_mut().enumerate() {
            let offset = offsets.floats::<3>(doc, buffers, i);
            for axis in 0..3 {
                position[axis] += weight * offset[axis];
            }
        }
    }
    Ok(positions)
}

/// The coordinate limits of [`StaticModel::new`].
fn limit_positions(positions: &[[f32; 3]], m: [[f32; 4]; 4]) -> Result<(), Error> {
    for p in positions {
        if !p.iter().all(|x| x.is_finite() && x.abs() <= 1.0e6) {
            return Err(invalid("nonfinite/out-of-range vertex"));
        }
        let world: [f32; 3] = std::array::from_fn(|r| m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r]);
        if !world.iter().all(|x| x.is_finite() && x.abs() <= 1.0e9) {
            return Err(invalid("world vertex exceeds range"));
        }
    }
    Ok(())
}
