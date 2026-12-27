//! Rewrites the JSON of a common exporter file into the strict schema and
//! notes every change. A field this does not know stays, so the strict schema
//! still rejects it.
use super::notes::{is_appearance_extension, short, ImportNote, Item, Owner};
use super::{Document, TEXTURE_TRANSFORM};
use crate::{invalid, Error, ScalarFactors};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

mod materials;
mod unique;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    /// A renderable static model.
    Model,
    /// A renderable model with its skins, morph targets and clips.
    #[cfg_attr(not(feature = "animation"), allow(dead_code))]
    Animated,
    /// Positions only: no material, image, normal or UV is read.
    Geometry,
}
impl Target {
    /// Whether materials, images and UVs are read.
    fn renders(self) -> bool {
        self != Self::Geometry
    }
}

const SINGLE_PARTS: [&str; 1] = ["asset"];
const ARRAY_PARTS: [&str; 12] = [
    "buffers", "bufferViews", "accessors", "images", "textures", "samplers", "materials", "meshes", "nodes", "scenes", "skins", "animations",
];
const INSTANCING: &str = "EXT_mesh_gpu_instancing";
const LIGHTS: &str = "KHR_lights_punctual";

struct Sanitizer {
    target: Target,
    used: BTreeSet<String>,
    seen: BTreeSet<String>,
    notes: Vec<ImportNote>,
}

pub(super) struct Sanitized {
    pub document: Document,
    pub notes: Vec<ImportNote>,
    /// Unless for [`Target::Geometry`], the carried factors per material.
    pub factors: Vec<Option<ScalarFactors>>,
    /// Unless for [`Target::Geometry`], the source entry of every image that is left.
    pub images: Vec<Item>,
}

pub(super) fn sanitize(json: &[u8], target: Target) -> Result<Sanitized, Error> {
    let mut root = unique::parse(json)?;
    let mut state = Sanitizer { target, used: BTreeSet::new(), seen: BTreeSet::new(), notes: Vec::new() };
    let object = root.as_object_mut().ok_or_else(|| invalid("glTF JSON must be an object"))?;
    state.extension_lists(object)?;
    state.cameras(object)?;
    if target != Target::Animated {
        for (index, animation) in take_array(object, "animations")?.iter().enumerate() {
            state.notes.push(ImportNote::AnimationIgnored { animation: Item::new(index, animation) });
        }
    }
    let (factors, images) = match target {
        Target::Model | Target::Animated => materials::approximate(object, &mut state.notes)?,
        Target::Geometry => {
            materials::remove(object, &mut state.notes)?;
            Default::default()
        }
    };
    state.extensions(object)?;
    state.primitives(object)?;
    reject_encoded_uris(object, "buffers")?;
    if target.renders() {
        reject_encoded_uris(object, "images")?;
    }
    let document = Document::deserialize(root).map_err(|e| invalid(format!("glTF: {e}")))?;
    Ok(Sanitized { document, notes: state.notes, factors, images })
}

impl Sanitizer {
    fn extension_lists(&mut self, root: &mut Map<String, Value>) -> Result<(), Error> {
        let used = names(root, "extensionsUsed")?;
        let required = names(root, "extensionsRequired")?;
        for name in &required {
            // Blender lists the lights as required whenever it exports one.
            let harmless = name == LIGHTS || !self.target.renders() && is_appearance_extension(name);
            if !harmless && name != TEXTURE_TRANSFORM {
                return Err(invalid(format!("unsupported required glTF extension {:?}", short(name))));
            }
            if !used.contains(name) {
                return Err(invalid("unsupported or inconsistent glTF extensions"));
            }
        }
        // The model paths keep the one extension the strict schema knows.
        if self.target.renders() && used.contains(TEXTURE_TRANSFORM) {
            root.insert("extensionsUsed".into(), json!([TEXTURE_TRANSFORM]));
            if required.contains(TEXTURE_TRANSFORM) {
                root.insert("extensionsRequired".into(), json!([TEXTURE_TRANSFORM]));
            }
            self.seen.insert(TEXTURE_TRANSFORM.into());
        }
        self.used = used;
        Ok(())
    }

    fn cameras(&mut self, root: &mut Map<String, Value>) -> Result<(), Error> {
        let cameras = take_array(root, "cameras")?;
        for node in array_mut(root, "nodes")? {
            if let Some(camera) = node.as_object_mut().and_then(|node| node.remove("camera")) {
                index_below(&camera, cameras.len(), "node camera")?;
            }
        }
        let notes = cameras.iter().enumerate().map(|(i, camera)| ImportNote::CameraIgnored { camera: Item::new(i, camera) });
        self.notes.extend(notes);
        Ok(())
    }

    /// Removes the `extensions` objects, except the texture transform of a kept base color texture.
    fn extensions(&mut self, root: &mut Map<String, Value>) -> Result<(), Error> {
        self.strip(root, &Owner::Document)?;
        for array in SINGLE_PARTS {
            if let Some(part) = root.get_mut(array).and_then(Value::as_object_mut) {
                self.strip(part, &Owner::Document)?;
            }
        }
        for array in ARRAY_PARTS {
            for (index, part) in array_mut(root, array)?.iter_mut().enumerate() {
                let owner = Owner::Part { array, item: Item::new(index, part) };
                let Some(part) = part.as_object_mut() else { continue };
                self.strip(part, &owner)?;
                if let Some(pbr) = part.get_mut("pbrMetallicRoughness").and_then(Value::as_object_mut) {
                    self.strip(pbr, &owner)?;
                }
                if let Some(primitives) = part.get_mut("primitives").and_then(Value::as_array_mut) {
                    for primitive in primitives.iter_mut().filter_map(Value::as_object_mut) {
                        self.strip(primitive, &owner)?;
                    }
                }
            }
        }
        let unseen = self.used.difference(&self.seen);
        let notes: Vec<_> = unseen
            .map(|name| ImportNote::ExtensionIgnored { extension: short(name), owner: Owner::Document })
            .collect();
        self.notes.extend(notes);
        Ok(())
    }

    fn strip(&mut self, part: &mut Map<String, Value>, owner: &Owner) -> Result<(), Error> {
        let Some(extensions) = part.remove("extensions") else { return Ok(()) };
        let Value::Object(extensions) = extensions else { return Err(invalid("glTF extensions must be an object")) };
        for name in extensions.into_iter().map(|(name, _)| name) {
            if !self.used.contains(&name) {
                return Err(invalid(format!("glTF extension {:?} is not listed in extensionsUsed", short(&name))));
            }
            if name == INSTANCING {
                return Err(invalid(format!("unsupported glTF extension {INSTANCING:?}: it adds copies of a mesh")));
            }
            self.notes.push(ImportNote::ExtensionIgnored { extension: short(&name), owner: owner.clone() });
            self.seen.insert(name);
        }
        Ok(())
    }

    fn primitives(&mut self, root: &mut Map<String, Value>) -> Result<(), Error> {
        let accessors = root.get("accessors").and_then(Value::as_array).map_or(0, Vec::len);
        let skinned = root.contains_key("skins");
        let default_weights = node_weights(root);
        let textured = materials::textured(root);
        for (mesh_index, mesh) in array_mut(root, "meshes")?.iter_mut().enumerate() {
            let item = Item::new(mesh_index, mesh);
            let Some(mesh) = mesh.as_object_mut() else { continue };
            let has_weight = weights_nonzero(mesh.get("weights")) || default_weights.contains(&mesh_index);
            let mut has_targets = false;
            for (slot, primitive) in array_mut(mesh, "primitives")?.iter_mut().enumerate() {
                let Some(primitive) = primitive.as_object_mut() else { continue };
                if let Some(attributes) = primitive.get_mut("attributes").and_then(Value::as_object_mut) {
                    self.attributes(attributes, &item, slot, accessors, skinned)?;
                    let material = primitive.get("material").and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok());
                    let has_uv = primitive["attributes"].get("TEXCOORD_0").is_some();
                    if let Some(material) = material.and_then(|i| textured.get(&i)).filter(|_| !has_uv) {
                        return Err(invalid(format!(
                            "mesh {item}, primitive {slot}: material {material} has a base color texture but the mesh has no UV map"
                        )));
                    }
                }
                let mode = primitive.get("mode").and_then(Value::as_u64).unwrap_or(4);
                if self.target.renders() && matches!(mode, 0..=3) {
                    return Err(invalid(format!(
                        "mesh {item}, primitive {slot}: points and lines are not supported, only triangles"
                    )));
                }
                if self.target == Target::Animated {
                    self.target_attributes(primitive, &item, slot, accessors)?;
                } else if let Some(targets) = primitive.get("targets") {
                    has_targets = true;
                    let targets = targets.as_array().ok_or_else(|| invalid("morph targets must be an array"))?;
                    for index in targets.iter().filter_map(Value::as_object).flat_map(Map::values) {
                        index_below(index, accessors, "morph target")?;
                    }
                    if self.target == Target::Model {
                        primitive.remove("targets");
                    }
                }
            }
            if has_targets {
                self.morph_targets(mesh, item, has_weight)?;
            }
        }
        if self.target == Target::Model {
            for node in array_mut(root, "nodes")?.iter_mut().filter_map(Value::as_object_mut) {
                node.remove("weights");
            }
        }
        Ok(())
    }

    /// Keeps the offsets of the attributes that the animated model has.
    fn target_attributes(&mut self, primitive: &mut Map<String, Value>, mesh: &Item, slot: usize, accessors: usize) -> Result<(), Error> {
        let mut dropped = BTreeSet::new();
        for target in array_mut(primitive, "targets")?.iter_mut().filter_map(Value::as_object_mut) {
            let extra: Vec<String> = target.keys().filter(|name| !matches!(name.as_str(), "POSITION" | "NORMAL")).cloned().collect();
            for name in extra {
                if let Some(index) = target.remove(&name) {
                    index_below(&index, accessors, "morph target")?;
                }
                dropped.insert(name);
            }
        }
        let notes = dropped.into_iter().map(|name| ImportNote::AttributeIgnored {
            mesh: mesh.clone(),
            primitive: slot,
            attribute: format!("morph target {}", short(&name)),
        });
        self.notes.extend(notes);
        Ok(())
    }

    /// The geometry path keeps the targets; the model path can only drop ones without effect.
    fn morph_targets(&mut self, mesh: &mut Map<String, Value>, item: Item, has_weight: bool) -> Result<(), Error> {
        if self.target == Target::Model {
            if has_weight {
                return Err(invalid(format!("mesh {item}: morph targets with nonzero weights change the shape and are not supported")));
            }
            mesh.remove("weights");
        }
        self.notes.push(if has_weight {
            ImportNote::MorphTargetsApplied { mesh: item }
        } else {
            ImportNote::MorphTargetsIgnored { mesh: item }
        });
        Ok(())
    }

    fn attributes(
        &mut self,
        attributes: &mut Map<String, Value>,
        mesh: &Item,
        primitive: usize,
        accessors: usize,
        skinned: bool,
    ) -> Result<(), Error> {
        let kept: &[&str] = match self.target {
            Target::Model => &["POSITION", "NORMAL", "TEXCOORD_0"],
            Target::Animated => &["POSITION", "NORMAL", "TEXCOORD_0", "JOINTS_0", "WEIGHTS_0"],
            Target::Geometry => &["POSITION", "JOINTS_0", "WEIGHTS_0"],
        };
        // Geometry never reads these, so they are not worth a note.
        let silent = |name: &str| self.target == Target::Geometry && matches!(name, "NORMAL" | "TEXCOORD_0");
        let extra: Vec<String> = attributes.keys().filter(|name| !kept.contains(&name.as_str())).cloned().collect();
        for name in extra {
            if let Some(index) = attributes.remove(&name) {
                index_below(&index, accessors, "vertex attribute")?;
            }
            let more_influences = name.starts_with("JOINTS_") || name.starts_with("WEIGHTS_");
            if self.target != Target::Model && skinned && more_influences && !kept.contains(&name.as_str()) {
                return Err(invalid(format!(
                    "mesh {mesh}: more than 4 joint influences ({:?}) are not supported",
                    short(&name)
                )));
            }
            if !silent(&name) {
                self.notes.push(ImportNote::AttributeIgnored { mesh: mesh.clone(), primitive, attribute: short(&name) });
            }
        }
        Ok(())
    }
}

/// Meshes that a node gives a nonzero morph weight.
fn node_weights(root: &Map<String, Value>) -> BTreeSet<usize> {
    let nodes = root.get("nodes").and_then(Value::as_array);
    nodes
        .into_iter()
        .flatten()
        .filter(|node| weights_nonzero(node.get("weights")))
        .filter_map(|node| node.get("mesh").and_then(Value::as_u64))
        .filter_map(|mesh| usize::try_from(mesh).ok())
        .collect()
}

fn weights_nonzero(weights: Option<&Value>) -> bool {
    weights.and_then(Value::as_array).into_iter().flatten().any(|weight| weight.as_f64() != Some(0.0))
}

fn names(root: &mut Map<String, Value>, key: &str) -> Result<BTreeSet<String>, Error> {
    let values = take_array(root, key)?;
    let mut names = BTreeSet::new();
    for value in values {
        match value {
            Value::String(name) if names.insert(name.clone()) => {}
            _ => return Err(invalid("unsupported or inconsistent glTF extensions")),
        }
    }
    Ok(names)
}

fn take_array(object: &mut Map<String, Value>, key: &str) -> Result<Vec<Value>, Error> {
    match object.remove(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(values)) => Ok(values),
        Some(_) => Err(invalid(format!("glTF {key} must be an array"))),
    }
}

/// The array at `key`, or an empty slice when it is absent.
fn array_mut<'a>(object: &'a mut Map<String, Value>, key: &str) -> Result<&'a mut [Value], Error> {
    match object.get_mut(key) {
        None => Ok(&mut []),
        Some(Value::Array(values)) => Ok(values),
        Some(_) => Err(invalid(format!("glTF {key} must be an array"))),
    }
}

fn index_below(value: &Value, len: usize, label: &str) -> Result<usize, Error> {
    value
        .as_u64()
        .and_then(|index| usize::try_from(index).ok())
        .filter(|&index| index < len)
        .ok_or_else(|| invalid(format!("{label} index out of range")))
}

/// Names a percent-encoded file reference; exporters write one for spaces and non-ASCII names.
fn reject_encoded_uris(root: &mut Map<String, Value>, key: &str) -> Result<(), Error> {
    for part in array_mut(root, key)?.iter() {
        let Some(uri) = part.get("uri").and_then(Value::as_str) else { continue };
        if !uri.starts_with("data:") && uri.contains('%') {
            return Err(invalid(format!(
                "percent-encoded URI {:?} is not supported: rename the files or export a .glb",
                short(uri)
            )));
        }
    }
    Ok(())
}
