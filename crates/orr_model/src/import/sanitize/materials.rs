//! Materials, textures and images of a common exporter file.
use super::super::notes::{short, ImportNote, Item, MaterialMap};
use super::{array_mut, index_below, take_array};
use crate::{invalid, Error, ScalarFactors, MAX_IMAGES, MAX_MATERIALS};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

const NEAREST: u64 = 9728;
const LINEAR: u64 = 9729;

/// Drops every material, texture and image without reading them.
pub(super) fn remove(root: &mut Map<String, Value>, notes: &mut Vec<ImportNote>) -> Result<(), Error> {
    for (index, material) in take_array(root, "materials")?.iter().enumerate() {
        notes.push(ImportNote::MaterialIgnored { material: Item::new(index, material) });
    }
    for (index, image) in take_array(root, "images")?.iter().enumerate() {
        notes.push(ImportNote::ImageIgnored { image: Item::new(index, image) });
    }
    root.remove("textures");
    root.remove("samplers");
    for mesh in array_mut(root, "meshes")? {
        let Some(mesh) = mesh.as_object_mut() else { continue };
        for primitive in array_mut(mesh, "primitives")?.iter_mut().filter_map(Value::as_object_mut) {
            primitive.remove("material");
        }
    }
    Ok(())
}

/// Turns the materials into the opaque single-sided diffuse form and keeps
/// only the base color textures and their images. Returns the factors each
/// material had, `None` where they are diffuse or unusable, and the source
/// entries of the kept images.
pub(super) fn approximate(root: &mut Map<String, Value>, notes: &mut Vec<ImportNote>) -> Result<(Vec<Option<ScalarFactors>>, Vec<Item>), Error> {
    let texture_count = root.get("textures").and_then(Value::as_array).map_or(0, Vec::len);
    let materials = array_mut(root, "materials")?;
    if materials.len() > MAX_MATERIALS {
        return Err(invalid("glTF collection budget exceeded"));
    }
    let mut factors = Vec::new();
    for (index, material) in materials.iter_mut().enumerate() {
        let item = Item::new(index, material);
        let material = material.as_object_mut().ok_or_else(|| invalid("material must be an object"))?;
        factors.push(diffuse(material, &item, texture_count, notes)?);
    }
    default_material(root, notes)?;
    let textures = keep_base_color_textures(root)?;
    let images = keep_images(root, &textures, notes)?;
    samplers(root, notes)?;
    Ok((factors, images))
}

fn diffuse(material: &mut Map<String, Value>, item: &Item, textures: usize, notes: &mut Vec<ImportNote>) -> Result<Option<ScalarFactors>, Error> {
    if let Some(mode) = material.get("alphaMode").and_then(Value::as_str).filter(|&mode| mode != "OPAQUE") {
        return Err(invalid(format!("material {item}: alpha mode {:?} is not supported", short(mode))));
    }
    if material.get("doubleSided") == Some(&Value::Bool(true)) {
        material.remove("doubleSided");
        notes.push(ImportNote::DoubleSided { material: item.clone() });
    }
    let mut ignored = |map| notes.push(ImportNote::MaterialMapIgnored { material: item.clone(), map });
    for (key, map) in [("normalTexture", MaterialMap::Normal), ("occlusionTexture", MaterialMap::Occlusion)] {
        if let Some(info) = material.remove(key) {
            texture_index(&info, textures)?;
            ignored(map);
        }
    }
    let emissive_texture = material.remove("emissiveTexture");
    if let Some(info) = &emissive_texture {
        texture_index(info, textures)?;
    }
    let emissive_factor = material.remove("emissiveFactor");
    let glows = emissive_factor.as_ref().and_then(Value::as_array).into_iter().flatten().any(|v| v.as_f64() != Some(0.0));
    if emissive_texture.is_some() || glows {
        ignored(MaterialMap::Emissive);
    }
    let pbr = material.entry("pbrMetallicRoughness").or_insert_with(|| json!({}));
    let pbr = pbr.as_object_mut().ok_or_else(|| invalid("pbrMetallicRoughness must be an object"))?;
    if let Some(info) = pbr.get("baseColorTexture") {
        base_color_uv_set(info, item)?;
    }
    let textured = pbr.remove("metallicRoughnessTexture");
    if let Some(info) = &textured {
        texture_index(info, textures)?;
        ignored(MaterialMap::MetallicRoughness);
    }
    // glTF defaults both factors to 1.
    let metallic = factor(pbr, "metallicFactor")?;
    let roughness = factor(pbr, "roughnessFactor")?;
    let mut scalar = None;
    // With a texture the factors only scale its texels, so alone they are not the surface.
    if textured.is_none() && (metallic, roughness) != (0.0, 1.0) && [metallic, roughness].iter().all(|v| (0.0..=1.0).contains(v)) {
        scalar = Some(ScalarFactors { metallic: metallic as f32, roughness: roughness as f32 });
        notes.push(ImportNote::ScalarFactorsKept { material: item.clone(), metallic, roughness });
    } else {
        if metallic != 0.0 {
            notes.push(ImportNote::Metallic { material: item.clone(), factor: metallic });
        }
        if roughness != 1.0 {
            notes.push(ImportNote::Roughness { material: item.clone(), factor: roughness });
        }
    }
    pbr.insert("metallicFactor".into(), json!(0));
    pbr.insert("roughnessFactor".into(), json!(1));
    Ok(scalar)
}

/// Names the material, which the strict check of the same rule does not.
/// A value of another type is left for the schema to refuse.
fn base_color_uv_set(info: &Value, item: &Item) -> Result<(), Error> {
    let transform = info.pointer("/extensions/KHR_texture_transform/texCoord");
    match transform.or_else(|| info.get("texCoord")).and_then(Value::as_i64) {
        // Blender 5 writes -1 when the mesh has no UV map.
        Some(set) if set < 0 => Err(invalid(format!("material {item} has a base color texture but its mesh has no UV map"))),
        Some(set) if set > 0 => Err(invalid(format!(
            "material {item}: the base color texture uses UV map {set}, only the first one (TEXCOORD_0) is supported"
        ))),
        _ => Ok(()),
    }
}

/// The materials with a base color texture. Empty for the geometry reader, which removed them.
pub(super) fn textured(root: &Map<String, Value>) -> BTreeMap<usize, Item> {
    let materials = root.get("materials").and_then(Value::as_array);
    let materials = materials.into_iter().flatten().enumerate();
    materials
        .filter(|(_, material)| material.pointer("/pbrMetallicRoughness/baseColorTexture").is_some())
        .map(|(index, material)| (index, Item::new(index, material)))
        .collect()
}

fn factor(pbr: &Map<String, Value>, key: &str) -> Result<f64, Error> {
    let Some(value) = pbr.get(key) else { return Ok(1.0) };
    value.as_f64().filter(|v| v.is_finite()).ok_or_else(|| invalid(format!("{key} must be a number")))
}

fn texture_index(info: &Value, textures: usize) -> Result<usize, Error> {
    index_below(info.get("index").unwrap_or(&Value::Null), textures, "material texture")
}

fn default_material(root: &mut Map<String, Value>, notes: &mut Vec<ImportNote>) -> Result<(), Error> {
    let fallback = root.get("materials").and_then(Value::as_array).map_or(0, Vec::len);
    let mut needed = false;
    for (mesh_index, mesh) in array_mut(root, "meshes")?.iter_mut().enumerate() {
        let item = Item::new(mesh_index, mesh);
        let Some(mesh) = mesh.as_object_mut() else { continue };
        for (slot, primitive) in array_mut(mesh, "primitives")?.iter_mut().enumerate() {
            let Some(primitive) = primitive.as_object_mut() else { continue };
            if !primitive.contains_key("material") {
                primitive.insert("material".into(), json!(fallback));
                notes.push(ImportNote::DefaultMaterial { mesh: item.clone(), primitive: slot });
                needed = true;
            }
        }
    }
    if needed {
        let materials = root.entry("materials").or_insert_with(|| json!([]));
        let materials = materials.as_array_mut().ok_or_else(|| invalid("glTF materials must be an array"))?;
        materials.push(json!({"pbrMetallicRoughness": {"metallicFactor": 0, "roughnessFactor": 1}}));
    }
    Ok(())
}

/// Removes unused textures, renumbers the references and returns the kept ones.
fn keep_base_color_textures(root: &mut Map<String, Value>) -> Result<Vec<Value>, Error> {
    let textures = take_array(root, "textures")?;
    if textures.len() > MAX_MATERIALS {
        return Err(invalid("glTF collection budget exceeded"));
    }
    let mut kept = BTreeMap::new();
    let mut list = Vec::new();
    for material in array_mut(root, "materials")? {
        let Some(info) = material.pointer_mut("/pbrMetallicRoughness/baseColorTexture") else { continue };
        let old = texture_index(info, textures.len())?;
        let new = *kept.entry(old).or_insert_with(|| {
            list.push(textures[old].clone());
            list.len() - 1
        });
        info["index"] = json!(new);
    }
    Ok(list)
}

/// Keeps the images of `textures`, so no other image is read.
fn keep_images(root: &mut Map<String, Value>, textures: &[Value], notes: &mut Vec<ImportNote>) -> Result<Vec<Item>, Error> {
    let images = take_array(root, "images")?;
    if images.len() > MAX_IMAGES {
        return Err(invalid("glTF collection budget exceeded"));
    }
    let mut kept = BTreeMap::new();
    let mut list = Vec::new();
    let mut items = Vec::new();
    let mut remapped = textures.to_vec();
    for texture in &mut remapped {
        let source = texture.get("source").unwrap_or(&Value::Null);
        let old = index_below(source, images.len(), "texture image")?;
        let new = *kept.entry(old).or_insert_with(|| {
            items.push(Item::new(old, &images[old]));
            list.push(images[old].clone());
            list.len() - 1
        });
        texture["source"] = json!(new);
    }
    for (index, image) in images.iter().enumerate() {
        if !kept.contains_key(&index) {
            notes.push(ImportNote::ImageIgnored { image: Item::new(index, image) });
        }
    }
    root.insert("images".into(), Value::Array(list));
    root.insert("textures".into(), Value::Array(remapped));
    Ok(items)
}

fn samplers(root: &mut Map<String, Value>, notes: &mut Vec<ImportNote>) -> Result<(), Error> {
    for (index, sampler) in array_mut(root, "samplers")?.iter_mut().enumerate() {
        let item = Item::new(index, sampler);
        let Some(sampler) = sampler.as_object_mut() else { continue };
        let min = sampler.get("minFilter").and_then(Value::as_u64);
        let mag = sampler.get("magFilter").and_then(Value::as_u64);
        // 9984..=9987 are the mipmap filters; the odd ones are linear within a level.
        let base = match min {
            None => LINEAR,
            Some(v @ (NEAREST | LINEAR)) => v,
            Some(v @ 9984..=9987) => NEAREST + v % 2,
            Some(_) => continue,
        };
        let filter = match mag {
            None => base,
            Some(v @ (NEAREST | LINEAR)) => v,
            Some(_) => continue,
        };
        if min.unwrap_or(LINEAR) != filter || mag.unwrap_or(filter) != filter {
            sampler.insert("minFilter".into(), json!(filter));
            sampler.insert("magFilter".into(), json!(filter));
            notes.push(ImportNote::SamplerApproximated { sampler: item });
        }
    }
    Ok(())
}
