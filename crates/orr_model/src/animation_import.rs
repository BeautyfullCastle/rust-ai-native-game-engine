//! Strict, bounded glTF 2.0/GLB skeletal-animation import. No network reads.
//!
//! The shared resource parser retains the static importer's image/material and
//! containment checks. This entrypoint adds TRS nodes, four influences, skins,
//! and STEP/LINEAR/CUBICSPLINE TRS channels. Untargeted matrix nodes may encode a bounded
//! positive-scale TRS. Morph targets (POSITION and NORMAL offsets, sparse or dense)
//! and STEP/LINEAR/CUBICSPLINE weights channels are read; extra influence sets, targeted matrices,
//! unknown extensions and morph tangent offsets fail closed.
//! Declared base-color KHR_texture_transform is baked into UV0 at import only.
//! See https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html#skins
//! and https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html#animations.
use crate::{
    animation::*,
    import::{self, at, Accessor, AnimationSampler, Document, Loaded, PrimitiveDef},
    *,
};
use std::{collections::BTreeSet, path::Path};

pub mod common;
mod matrix;

/// Import from an immutable package snapshot, rejecting escaping symlinks/FIFOs.
pub fn import_path(root: &Path, asset_id: &str) -> Result<AnimatedModel, Error> {
    import::import_path_with(root, asset_id, |id, bytes, resolve| {
        import_with_resolver(id, bytes, resolve)
    })
}

/// URI resolver receives only normalized relative paths. Embedded GLB/data URI
/// resources do not call it; external resources are cached, hashed and bounded.
pub fn import_with_resolver(
    asset_id: &str,
    bytes: &[u8],
    resolver: impl FnMut(&str) -> Result<Vec<u8>, Error>,
) -> Result<AnimatedModel, Error> {
    build(asset_id, import::load_resources(asset_id, bytes, resolver, true)?)
}

fn build(asset_id: &str, loaded: Loaded) -> Result<AnimatedModel, Error> {
    let Loaded {
        doc,
        buffers,
        dependencies,
        materials,
        images,
        ..
    } = loaded;
    validate_document_limits(&doc)?;
    let (nodes, parents, active) = hierarchy(&doc)?;
    let skins = read_skins(&doc, &buffers, &parents, &active)?;
    let (clips, channels) = read_clips(&doc, &buffers)?;
    let (primitives, morphs) = read_primitives(&doc, &buffers, asset_id, &active)?;
    AnimatedModel::new(AnimatedSource {
        morph: Morphs { primitives: morphs, channels },
        format: "orr_animated_model".into(),
        version: 1,
        asset_id: asset_id.into(),
        dependencies,
        materials,
        images,
        nodes,
        skins,
        primitives,
        clips,
    })
}

// Called before resolving/decoding any resources as well as at this entrypoint.
pub(crate) fn validate_document_limits(doc: &Document) -> Result<(), Error> {
    if doc.skins.as_ref().is_some_and(Vec::is_empty)
        || doc.animations.as_ref().is_some_and(Vec::is_empty)
    {
        return Err(invalid("present skins/animations must not be empty"));
    }
    let skins = doc.skins.as_deref().unwrap_or_default();
    let clips = doc.animations.as_deref().unwrap_or_default();
    if skins.len() > MAX_SKINS || clips.len() > MAX_CLIPS {
        return Err(invalid("skin/clip collection budget exceeded"));
    }
    for skin in skins {
        if skin.joints.is_empty() || skin.joints.len() > MAX_JOINTS {
            return Err(invalid("skin joint budget exceeded"));
        }
    }
    for clip in clips {
        if clip.channels.is_empty()
            || clip.samplers.is_empty()
            || clip.channels.len() > MAX_CHANNELS
            || clip.samplers.len() > MAX_CHANNELS
        {
            return Err(invalid("animation channel/sampler budget exceeded"));
        }
    }
    Ok(())
}

type Hierarchy = (Vec<AnimatedNode>, Vec<Option<usize>>, Vec<bool>);
fn hierarchy(doc: &Document) -> Result<Hierarchy, Error> {
    // glTF forbids matrices on a node targeted by ANY animation, including
    // clips not currently sampled and nodes outside the selected scene. Scan
    // the complete source before converting even the first matrix.
    let mut targeted = vec![false; doc.nodes.len()];
    for clip in doc.animations.as_deref().unwrap_or_default() {
        for channel in &clip.channels {
            *targeted
                .get_mut(channel.target.node)
                .ok_or_else(|| invalid("animation target node index out of range"))? = true;
        }
    }
    let mut parents = vec![None; doc.nodes.len()];
    let mut nodes = Vec::with_capacity(doc.nodes.len());
    for (i, node) in doc.nodes.iter().enumerate() {
        let rest = if node.matrix.is_some() {
            // Retain shared affine, range, invertibility and matrix/TRS checks.
            let transform = node.transform()?;
            if targeted[i] {
                return Err(invalid("animation-targeted matrix nodes unsupported"));
            }
            matrix::decompose(transform)?
        } else {
            // Preserve the authored TRS path, including quaternion/sign bits.
            node.transform()?;
            Trs {
                translation: node.translation.unwrap_or([0.0; 3]),
                rotation: node.rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]),
                scale: node.scale.unwrap_or([1.0; 3]),
            }
        };
        if rest.scale.iter().any(|s| !s.is_finite() || *s <= 0.0) {
            return Err(invalid("animated node scale must be positive"));
        }
        if let Some(mesh) = node.mesh {
            at(&doc.meshes, mesh, "node mesh")?;
        }
        if let Some(skin) = node.skin {
            at(doc.skins.as_deref().unwrap_or_default(), skin, "node skin")?;
            if node.mesh.is_none() {
                return Err(invalid("skin node requires mesh"));
            }
        }
        for &child in &node.children {
            let parent = parents
                .get_mut(child)
                .ok_or_else(|| invalid("child index out of range"))?;
            if parent.replace(i).is_some() {
                return Err(invalid("duplicate child/multiple parents"));
            }
        }
        nodes.push(AnimatedNode {
            name: node._name.clone().unwrap_or_default(),
            children: node.children.iter().map(|&n| n as u32).collect(),
            rest,
        });
    }
    fn visit(i: usize, doc: &Document, state: &mut [u8], depth: usize) -> Result<(), Error> {
        if depth > import::MAX_DEPTH {
            return Err(invalid("node depth exceeded"));
        }
        if state[i] == 1 {
            return Err(invalid("node cycle"));
        }
        if state[i] == 2 {
            return Ok(());
        }
        state[i] = 1;
        for &child in &doc.nodes[i].children {
            visit(child, doc, state, depth + 1)?;
        }
        state[i] = 2;
        Ok(())
    }
    let mut state = vec![0; nodes.len()];
    // Root-first traversal prevents reverse-indexed unused trees hiding depth.
    for (i, parent) in parents.iter().enumerate() {
        if parent.is_none() {
            visit(i, doc, &mut state, 0)?;
        }
    }
    for i in 0..nodes.len() {
        visit(i, doc, &mut state, 0)?;
    }
    for scene in &doc.scenes {
        let mut seen = BTreeSet::new();
        for &root in &scene.nodes {
            if at(&parents, root, "scene root")?.is_some() || !seen.insert(root) {
                return Err(invalid("invalid/duplicate scene root"));
            }
        }
    }
    let scene = at(&doc.scenes, doc.scene.unwrap_or(0), "default scene")?;
    let mut active = vec![false; nodes.len()];
    let mut pending = scene.nodes.clone();
    while let Some(i) = pending.pop() {
        active[i] = true;
        pending.extend(&doc.nodes[i].children);
    }
    Ok((nodes, parents, active))
}

pub(crate) fn read_skins(
    doc: &Document,
    buffers: &[Vec<u8>],
    parents: &[Option<usize>],
    active: &[bool],
) -> Result<Vec<Skin>, Error> {
    let mut skins = Vec::new();
    for (slot, skin) in doc.skins.as_deref().unwrap_or_default().iter().enumerate() {
        let mut seen = BTreeSet::new();
        let mut root = None;
        for &joint in &skin.joints {
            at(&doc.nodes, joint, "joint node")?;
            if !seen.insert(joint) {
                return Err(invalid("duplicate joint node"));
            }
            let mut ancestor = joint;
            while let Some(parent) = parents[ancestor] {
                ancestor = parent;
            }
            if root
                .replace(ancestor)
                .is_some_and(|previous| previous != ancestor)
            {
                return Err(invalid("skin joints require common ancestor"));
            }
            if let Some(skeleton) = skin.skeleton {
                at(&doc.nodes, skeleton, "skeleton node")?;
                let mut current = Some(joint);
                while current.is_some_and(|i| i != skeleton) {
                    current = parents[current.unwrap()];
                }
                if current.is_none() {
                    return Err(invalid("skeleton is not a joint ancestor"));
                }
            }
        }
        let instantiated = doc
            .nodes
            .iter()
            .enumerate()
            .any(|(i, node)| active[i] && node.skin == Some(slot));
        if instantiated && skin.joints.iter().any(|&joint| !active[joint]) {
            return Err(invalid("skin joints must belong to selected scene"));
        }
        let inverse_bind_matrices = if let Some(index) = skin.inverse_bind_matrices {
            let a = at(&doc.accessors, index, "inverse bind accessor")?;
            data_accessor(doc, a)?;
            // A bounded subset accepts extra matrices permitted by glTF, but
            // validates every one and retains exactly the referenced joint set.
            if a.kind != "MAT4"
                || a.component_type != 5126
                || a.normalized
                || a.count < skin.joints.len()
            {
                return Err(invalid(
                    "inverse bind accessor must be f32 MAT4 with enough matrices",
                ));
            }
            let mut matrices = Vec::with_capacity(skin.joints.len());
            for i in 0..a.count {
                let values = a.floats::<16>(doc, buffers, i);
                let matrix = std::array::from_fn(|c| std::array::from_fn(|r| values[c * 4 + r]));
                normal_matrix(matrix)?;
                if determinant(matrix) <= 0.0 {
                    return Err(invalid("mirrored inverse bind matrices unsupported"));
                }
                if i < skin.joints.len() {
                    matrices.push(matrix);
                }
            }
            matrices
        } else {
            vec![IDENTITY; skin.joints.len()]
        };
        skins.push(Skin {
            name: skin.name.clone().unwrap_or_default(),
            joints: skin.joints.iter().map(|&i| i as u32).collect(),
            inverse_bind_matrices,
        });
    }
    Ok(skins)
}

fn data_accessor(doc: &Document, a: &Accessor) -> Result<(), Error> {
    let view = &doc.buffer_views[a.view_index()];
    if view.byte_stride.is_some() || view.target.is_some() {
        return Err(invalid(
            "animation/inverse-bind accessor cannot use vertex/index target or stride",
        ));
    }
    Ok(())
}

fn interpolation(sampler: &AnimationSampler) -> Result<Interpolation, Error> {
    match sampler.interpolation.as_deref().unwrap_or("LINEAR") {
        "STEP" => Ok(Interpolation::Step),
        "LINEAR" => Ok(Interpolation::Linear),
        "CUBICSPLINE" => Ok(Interpolation::CubicSpline),
        _ => Err(invalid("unsupported animation interpolation")),
    }
}
/// Target count of the mesh on node `node`, when every primitive of it has the same nonzero count.
fn node_targets(doc: &Document, node: usize) -> Option<usize> {
    let mesh = &doc.meshes[doc.nodes[node].mesh?];
    let count = mesh.primitives.first()?.morph_targets().len();
    (count > 0 && mesh.primitives.iter().all(|p| p.morph_targets().len() == count)).then_some(count)
}

fn read_clips(doc: &Document, buffers: &[Vec<u8>]) -> Result<(Vec<AnimationClip>, Vec<MorphChannel>), Error> {
    let mut clips = Vec::new();
    let mut morph_channels = Vec::new();
    let mut aggregate_keys = 0usize;
    let mut aggregate_bytes = 0usize;
    let mut sampler_keys = 0usize;
    for clip in doc.animations.as_deref().unwrap_or_default() {
        // Validate unused samplers too. Unknown output shapes/normalized integer
        // rotations cannot silently sneak in through an unreferenced sampler.
        for sampler in &clip.samplers {
            let cubic = interpolation(sampler)? == Interpolation::CubicSpline;
            let input = at(&doc.accessors, sampler.input, "animation input")?;
            let output = at(&doc.accessors, sampler.output, "animation output")?;
            data_accessor(doc, input)?;
            data_accessor(doc, output)?;
            sampler_keys = sampler_keys.saturating_add(output.count);
            // Morph weights: a scalar per target per key, checked against the target count per channel.
            let keyed = input.count.saturating_mul(if cubic { 3 } else { 1 });
            let scalar = output.kind == "SCALAR" && keyed > 0 && output.count % keyed == 0;
            if sampler_keys > MAX_ANIMATION_KEYS
                || input.component_type != 5126
                || input.normalized
                || input.kind != "SCALAR"
                || output.component_type != 5126
                || output.normalized
                || !(scalar || matches!(output.kind.as_str(), "VEC3" | "VEC4"))
                || (cubic && input.count < 2)
                || (!scalar && input.count.checked_mul(if cubic { 3 } else { 1 }) != Some(output.count))
            {
                return Err(invalid(
                    "animation sampler count/type/key budget mismatch; only f32 output supported",
                ));
            }
            if input.min.as_ref().is_none_or(|b| b.len() != 1)
                || input.max.as_ref().is_none_or(|b| b.len() != 1)
            {
                return Err(invalid("animation input bounds required"));
            }
            let mut previous = None;
            for i in 0..input.count {
                let [time] = input.floats::<1>(doc, buffers, i);
                if !time.is_finite()
                    || time < 0.0
                    || previous.is_some_and(|p| time <= p)
                    || time < input.min.as_ref().unwrap()[0]
                    || time > input.max.as_ref().unwrap()[0]
                {
                    return Err(invalid("animation times must be finite, nonnegative, bounded and strictly increasing"));
                }
                previous = Some(time);
            }
            for i in 0..output.count {
                for chunk in output.bytes(doc, buffers, i).chunks_exact(4) {
                    if !f32::from_le_bytes(chunk.try_into().expect("f32 component")).is_finite() {
                        return Err(invalid("animation output must be finite"));
                    }
                }
            }
        }
        let mut targets = BTreeSet::new();
        let mut channels = Vec::with_capacity(clip.channels.len());
        for channel in &clip.channels {
            at(&doc.nodes, channel.target.node, "animation target node")?;
            let sampler = at(&clip.samplers, channel.sampler, "animation sampler")?;
            let input = &doc.accessors[sampler.input];
            let output = &doc.accessors[sampler.output];
            let path = channel.target.path.as_str();
            if !targets.insert((channel.target.node, path)) {
                return Err(invalid("duplicate animation channel target/path"));
            }
            if path == "weights" {
                let k = node_targets(doc, channel.target.node).ok_or_else(|| invalid("weights animation needs a node whose mesh has morph targets"))?;
                let cubic = interpolation(sampler)? == Interpolation::CubicSpline;
                if output.kind != "SCALAR" || input.count.checked_mul(k * if cubic { 3 } else { 1 }) != Some(output.count) {
                    return Err(invalid("weights animation needs one f32 per morph target per key, times three for cubic"));
                }
                aggregate_keys = aggregate_keys.saturating_add(output.count);
                aggregate_bytes = aggregate_bytes.saturating_add(input.count.saturating_mul(4)).saturating_add(output.count.saturating_mul(4));
                if aggregate_keys > MAX_ANIMATION_KEYS || aggregate_bytes > MAX_ANIMATION_BYTES {
                    return Err(invalid("animation output shape/aggregate key budget mismatch"));
                }
                morph_channels.push(MorphChannel {
                    clip: clips.len() as u32,
                    node: channel.target.node as u32,
                    interpolation: interpolation(sampler)?,
                    times: (0..input.count).map(|i| input.floats::<1>(doc, buffers, i)[0]).collect(),
                    weights: (0..output.count).map(|i| output.floats::<1>(doc, buffers, i)[0]).collect(),
                });
                continue;
            }
            let kind = match path {
                "translation" | "scale" => "VEC3",
                "rotation" => "VEC4",
                _ => return Err(invalid("unsupported animation target path")),
            };
            aggregate_keys = aggregate_keys.saturating_add(output.count);
            aggregate_bytes = aggregate_bytes
                .saturating_add(input.count.saturating_mul(4))
                .saturating_add(
                    output
                        .count
                        .saturating_mul(if kind == "VEC4" { 16 } else { 12 }),
                );
            if aggregate_keys > MAX_ANIMATION_KEYS
                || aggregate_bytes > MAX_ANIMATION_BYTES
                || output.kind != kind
            {
                return Err(invalid(
                    "animation output shape/aggregate key budget mismatch",
                ));
            }
            let values = match path {
                "translation" => ChannelValues::Translation(
                    (0..output.count)
                        .map(|i| output.floats::<3>(doc, buffers, i))
                        .collect(),
                ),
                "scale" => ChannelValues::Scale(
                    (0..output.count)
                        .map(|i| output.floats::<3>(doc, buffers, i))
                        .collect(),
                ),
                _ => ChannelValues::Rotation(
                    (0..output.count)
                        .map(|i| output.floats::<4>(doc, buffers, i))
                        .collect(),
                ),
            };
            channels.push(AnimationChannel {
                node: channel.target.node as u32,
                interpolation: interpolation(sampler)?,
                times: (0..input.count)
                    .map(|i| input.floats::<1>(doc, buffers, i)[0])
                    .collect(),
                values,
            });
        }
        clips.push(AnimationClip {
            name: clip.name.clone().unwrap_or_default(),
            channels,
        });
    }
    Ok((clips, morph_channels))
}

/// Checks the morph targets of a primitive: POSITION and optional NORMAL
/// offsets, f32 VEC3, one per vertex.
fn validate_targets(doc: &Document, p: &PrimitiveDef, vertices: usize) -> Result<(), Error> {
    if p.targets.as_ref().is_some_and(|t| t.is_empty() || t.len() > MAX_MORPH_TARGETS) {
        return Err(invalid("morph targets must be present with 1 to 8 entries"));
    }
    for target in p.morph_targets() {
        if !target.contains_key("POSITION") || target.keys().any(|k| k != "POSITION" && k != "NORMAL") {
            return Err(invalid("morph targets need POSITION and may have NORMAL only"));
        }
        for &index in target.values() {
            let a = at(&doc.accessors, index, "morph target")?;
            vertex_accessor(doc, a)?;
            if a.component_type != 5126 || a.normalized || a.kind != "VEC3" || a.count != vertices {
                return Err(invalid("morph target offsets must be f32 VEC3, one per vertex"));
            }
        }
    }
    Ok(())
}

/// The morph targets and default weights of `primitive` on `node`, read as offsets per vertex.
fn read_morph(doc: &Document, buffers: &[Vec<u8>], node: &crate::import::Node, mesh: &crate::import::Mesh, primitive: &PrimitiveDef, index: usize) -> Result<Option<PrimitiveMorph>, Error> {
    if primitive.morph_targets().is_empty() {
        return Ok(None);
    }
    let read = |accessor: Option<&usize>| -> Vec<[f32; 3]> {
        accessor.map_or_else(Vec::new, |&a| {
            let a = &doc.accessors[a];
            (0..a.count).map(|i| a.floats::<3>(doc, buffers, i)).collect()
        })
    };
    let targets = primitive
        .morph_targets()
        .iter()
        .enumerate()
        .map(|(i, target)| MorphTarget { name: format!("target{i}"), positions: read(target.get("POSITION")), normals: read(target.get("NORMAL")) })
        .collect::<Vec<_>>();
    let weights = node.weights.clone().or_else(|| mesh.weights.clone()).unwrap_or_else(|| vec![0.0; targets.len()]);
    if weights.len() != targets.len() {
        return Err(invalid("morph weights count differs from the target count"));
    }
    Ok(Some(PrimitiveMorph { primitive: index as u32, targets, weights }))
}

fn validate_primitive(doc: &Document, p: &PrimitiveDef) -> Result<bool, Error> {
    let has_skin = p.attributes.contains_key("JOINTS_0") || p.attributes.contains_key("WEIGHTS_0");
    let has_uv = p.attributes.contains_key("TEXCOORD_0");
    let expected = 2 + usize::from(has_uv) + if has_skin { 2 } else { 0 };
    if p.mode.unwrap_or(4) != 4
        || p.attributes.len() != expected
        || !["POSITION", "NORMAL"]
            .iter()
            .all(|key| p.attributes.contains_key(*key))
        || (crate::import::requires_uv(doc, p)? && !has_uv)
        || (has_skin
            && (!p.attributes.contains_key("JOINTS_0") || !p.attributes.contains_key("WEIGHTS_0")))
    {
        return Err(invalid("requires TRIANGLES with POSITION/NORMAL, optional UV0 (required for textured materials), and at most JOINTS_0/WEIGHTS_0; additional influences unsupported"));
    }
    validate_targets(doc, p, at(&doc.accessors, p.attributes["POSITION"], "POSITION")?.count)?;
    crate::import::material_index(doc, p)?;
    let pos = at(&doc.accessors, p.attributes["POSITION"], "POSITION")?;
    if pos.count > MAX_VERTICES {
        return Err(invalid("vertex budget exceeded"));
    }
    for (name, kind) in [
        ("POSITION", "VEC3"),
        ("NORMAL", "VEC3"),
        ("TEXCOORD_0", "VEC2"),
    ] {
        let Some(&index) = p.attributes.get(name) else {
            continue;
        };
        let a = at(&doc.accessors, index, name)?;
        if a.kind != kind || a.count != pos.count {
            return Err(invalid("vertex attribute type/count mismatch"));
        }
        if name == "TEXCOORD_0" {
            import::validate_uv(doc, a)?;
            // Keep the existing f32 vertex alignment policy. New integer UVs
            // use the shared UV-specific relative offset/stride contract.
            if a.component_type == 5126 {
                vertex_accessor(doc, a)?;
            }
        } else {
            if a.component_type != 5126 || a.normalized {
                return Err(invalid("vertex attribute type/count mismatch"));
            }
            vertex_accessor(doc, a)?;
        }
    }
    if pos.min.as_ref().is_none_or(|v| v.len() != 3)
        || pos.max.as_ref().is_none_or(|v| v.len() != 3)
    {
        return Err(invalid("POSITION bounds required"));
    }
    if has_skin {
        validate_skin_attributes(doc, p, pos.count)?;
    }
    let Some(index) = p.indices else {
        import::validate_sequential_count(pos.count)?;
        return Ok(has_skin);
    };
    let idx = at(&doc.accessors, index, "indices")?;
    let view = &doc.buffer_views[idx.view_index()];
    if idx.kind != "SCALAR"
        || !matches!(idx.component_type, 5121 | 5123 | 5125)
        || idx.normalized
        || idx.count % 3 != 0
        || view.byte_stride.is_some()
        || view.target.is_some_and(|n| n != 34963)
    {
        return Err(invalid("invalid triangle indices"));
    }
    Ok(has_skin)
}
pub(crate) fn validate_skin_attributes(doc: &Document, p: &PrimitiveDef, vertices: usize) -> Result<(), Error> {
    for name in ["JOINTS_0", "WEIGHTS_0"] {
        let index = *p.attributes.get(name).ok_or_else(|| invalid("node skin and primitive influences must agree"))?;
        let a = at(&doc.accessors, index, name)?;
        vertex_accessor(doc, a)?;
        let valid = if name == "JOINTS_0" {
            matches!(a.component_type, 5121 | 5123) && !a.normalized
        } else {
            (a.component_type == 5126 && !a.normalized)
                || (matches!(a.component_type, 5121 | 5123) && a.normalized)
        };
        if !valid || a.kind != "VEC4" || a.count != vertices {
            return Err(invalid(
                "JOINTS_0/WEIGHTS_0 type/normalization/count mismatch",
            ));
        }
    }
    Ok(())
}

fn vertex_accessor(doc: &Document, a: &Accessor) -> Result<(), Error> {
    let view = &doc.buffer_views[a.view_index()];
    // Vertex attributes are four-byte aligned, even u8/u16 influence streams.
    let (size, count) = a.layout()?;
    if view.target.is_some_and(|n| n != 34962)
        || (view.byte_offset + a.byte_offset) % 4 != 0
        || view.byte_stride.unwrap_or(size * count) % 4 != 0
    {
        return Err(invalid("vertex attribute target/alignment mismatch"));
    }
    Ok(())
}

pub(crate) fn influences(
    doc: &Document,
    buffers: &[Vec<u8>],
    primitive: &PrimitiveDef,
    i: usize,
    joint_count: usize,
) -> Result<([u32; 4], [f32; 4]), Error> {
    let joint = &doc.accessors[primitive.attributes["JOINTS_0"]];
    let weight = &doc.accessors[primitive.attributes["WEIGHTS_0"]];
    let joint_bytes = joint.bytes(doc, buffers, i);
    let weight_bytes = weight.bytes(doc, buffers, i);
    let joints = std::array::from_fn(|n| {
        if joint.component_type == 5121 {
            u32::from(joint_bytes[n])
        } else {
            u32::from(u16::from_le_bytes(
                joint_bytes[n * 2..n * 2 + 2].try_into().expect("u16 joint"),
            ))
        }
    });
    if matches!(weight.component_type, 5121 | 5123) {
        let (raw_sum, unit): (u32, u32) = if weight.component_type == 5121 {
            (weight_bytes.iter().map(|&v| u32::from(v)).sum(), 255)
        } else {
            (
                weight_bytes
                    .chunks_exact(2)
                    .map(|v| u32::from(u16::from_le_bytes(v.try_into().expect("u16 weight"))))
                    .sum(),
                65535,
            )
        };
        if raw_sum != unit {
            return Err(invalid(
                "normalized integer skin weights must sum exactly to 255/65535",
            ));
        }
    }
    let mut weights: [f32; 4] = std::array::from_fn(|n| match weight.component_type {
        5121 => f32::from(weight_bytes[n]) / 255.0,
        5123 => {
            f32::from(u16::from_le_bytes(
                weight_bytes[n * 2..n * 2 + 2]
                    .try_into()
                    .expect("u16 weight"),
            )) / 65535.0
        }
        _ => f32::from_le_bytes(
            weight_bytes[n * 4..n * 4 + 4]
                .try_into()
                .expect("f32 weight"),
        ),
    });
    if joints.iter().any(|&j| j as usize >= joint_count)
        || weights
            .iter()
            .any(|w| !w.is_finite() || *w < 0.0 || *w > 1.0)
    {
        return Err(invalid(
            "invalid joint index or nonfinite/negative/out-of-range weight",
        ));
    }
    for a in 0..4 {
        for b in a + 1..4 {
            if weights[a] > 0.0 && weights[b] > 0.0 && joints[a] == joints[b] {
                return Err(invalid("duplicate nonzero joint influence"));
            }
        }
    }
    let sum: f32 = weights.iter().sum();
    // Integer weights have already passed their exact raw-sum requirement.
    // Only small floating-point arithmetic error is normalized away.
    let tolerance = 1.0e-4;
    if !sum.is_finite() || sum <= 0.0 || (sum - 1.0).abs() > tolerance {
        return Err(invalid("skin weights must have a nonzero unit sum"));
    }
    for value in &mut weights {
        *value /= sum;
    }
    Ok((joints, weights))
}
fn read_primitives(
    doc: &Document,
    buffers: &[Vec<u8>],
    asset_id: &str,
    active: &[bool],
) -> Result<(Vec<AnimatedPrimitive>, Vec<PrimitiveMorph>), Error> {
    let (mut count, mut source_vertices, mut source_indices) = (0usize, 0usize, 0usize);
    for mesh in &doc.meshes {
        count = count.saturating_add(mesh.primitives.len());
        if mesh.primitives.is_empty() || count > MAX_PRIMITIVES {
            return Err(invalid("primitive budget exceeded"));
        }
        if mesh.weights.as_ref().is_some_and(|w| mesh.primitives.iter().any(|p| p.morph_targets().len() != w.len())) {
            return Err(invalid("mesh weights need one morph target per weight on every primitive"));
        }
        for primitive in &mesh.primitives {
            let has_skin = validate_primitive(doc, primitive)?;
            let pos = &doc.accessors[primitive.attributes["POSITION"]];
            let normal = &doc.accessors[primitive.attributes["NORMAL"]];
            let uv = primitive
                .attributes
                .get("TEXCOORD_0")
                .map(|&index| &doc.accessors[index]);
            let index_count = import::primitive_index_count(doc, primitive);
            source_vertices = source_vertices.saturating_add(pos.count);
            source_indices = source_indices.saturating_add(index_count);
            if source_vertices > MAX_VERTICES || source_indices > MAX_INDICES {
                return Err(invalid("source geometry aggregate budget exceeded"));
            }
            // Validate values even for meshes unused by the selected scene.
            for i in 0..pos.count {
                let position = pos.floats::<3>(doc, buffers, i);
                let normal = normal.floats::<3>(doc, buffers, i);
                let uv = uv.map_or([0.0; 2], |a| import::decode_uv(a, doc, buffers, i));
                if (0..3).any(|c| {
                    !position[c].is_finite()
                        || position[c].abs() > 1.0e6
                        || position[c] < pos.min.as_ref().unwrap()[c]
                        || position[c] > pos.max.as_ref().unwrap()[c]
                }) || !normal.iter().all(|v| v.is_finite())
                    || !(0.99..=1.01).contains(&normal.iter().map(|v| v * v).sum::<f32>())
                    || uv.iter().any(|v| !v.is_finite() || v.abs() > 65536.0)
                {
                    return Err(invalid("invalid source vertex position/normal/UV"));
                }
                // Validate transformed UV even for unused meshes/nonselected nodes.
                // The shared helper also validates source UV before zero scaling.
                import::primitive_uv(doc, primitive, uv)?;
                if has_skin {
                    influences(doc, buffers, primitive, i, usize::MAX)?;
                }
            }
            for i in 0..index_count {
                let index = import::primitive_index(doc, buffers, primitive, i);
                if index as usize >= pos.count {
                    return Err(invalid("source index out of range"));
                }
            }
        }
    }
    let (mut vertices_total, mut indices_total) = (0usize, 0usize);
    let mut primitives = Vec::new();
    let mut morphs = Vec::new();
    for (node_id, node) in doc.nodes.iter().enumerate() {
        if node.weights.as_ref().is_some_and(|w| node.mesh.is_none_or(|m| doc.meshes[m].primitives.iter().any(|p| p.morph_targets().len() != w.len()))) {
            return Err(invalid("node weights need a mesh with one morph target per weight"));
        }
        let Some(mesh_id) = node.mesh else {
            continue;
        };
        let mesh = &doc.meshes[mesh_id];
        for (slot, primitive) in mesh.primitives.iter().enumerate() {
            let has_skin = primitive.attributes.contains_key("JOINTS_0");
            if has_skin != node.skin.is_some() {
                return Err(invalid("node skin and primitive influences must agree"));
            }
            let pos = &doc.accessors[primitive.attributes["POSITION"]];
            let normal = &doc.accessors[primitive.attributes["NORMAL"]];
            let uv = primitive
                .attributes
                .get("TEXCOORD_0")
                .map(|&index| &doc.accessors[index]);
            let index_count = import::primitive_index_count(doc, primitive);
            vertices_total = vertices_total.saturating_add(pos.count);
            indices_total = indices_total.saturating_add(index_count);
            if vertices_total > MAX_VERTICES
                || indices_total > MAX_INDICES
                || primitives.len() >= MAX_PRIMITIVES
            {
                return Err(invalid("expanded animated geometry budget exceeded"));
            }
            // Joint references are validated against every instantiated skin,
            // including nodes outside the chosen scene; no large allocation.
            if !active[node_id] {
                if let Some(skin_id) = node.skin {
                    let count = doc.skins.as_ref().unwrap()[skin_id].joints.len();
                    for i in 0..pos.count {
                        influences(doc, buffers, primitive, i, count)?;
                    }
                }
                continue;
            }
            let mut vertices = Vec::with_capacity(pos.count);
            for i in 0..pos.count {
                let position = pos.floats::<3>(doc, buffers, i);
                if (0..3).any(|c| {
                    !position[c].is_finite()
                        || position[c] < pos.min.as_ref().unwrap()[c]
                        || position[c] > pos.max.as_ref().unwrap()[c]
                }) {
                    return Err(invalid("invalid POSITION bounds/value"));
                }
                let (joints, weights) = if let Some(skin_id) = node.skin {
                    let joint_count = doc.skins.as_ref().unwrap()[skin_id].joints.len();
                    influences(doc, buffers, primitive, i, joint_count)?
                } else {
                    ([0; 4], [1.0, 0.0, 0.0, 0.0])
                };
                vertices.push(SkinnedVertex {
                    vertex: Vertex {
                        position,
                        normal: normal.floats(doc, buffers, i),
                        uv: import::primitive_uv(
                            doc,
                            primitive,
                            uv.map_or([0.0; 2], |a| import::decode_uv(a, doc, buffers, i)),
                        )?,
                    },
                    joints,
                    weights,
                });
            }
            let mut indices = Vec::with_capacity(index_count);
            for i in 0..index_count {
                let index = import::primitive_index(doc, buffers, primitive, i);
                if index as usize >= pos.count {
                    return Err(invalid("index out of range"));
                }
                indices.push(index);
            }
            morphs.extend(read_morph(doc, buffers, node, mesh, primitive, primitives.len())?);
            primitives.push(AnimatedPrimitive {
                id: format!("{asset_id}#node={node_id}/mesh={mesh_id}/primitive={slot}"),
                node: node_id as u32,
                skin: node.skin.map(|i| i as u32),
                vertices,
                indices,
                material: crate::import::material_index(doc, primitive)? as u32,
            });
        }
    }
    Ok((primitives, morphs))
}
