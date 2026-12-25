//! A file laid out as the glTF 2.0 specification allows and as exporters such
//! as Blender write it. Built by hand; no exporter produced it.
use serde_json::{json, Value};

// Only the material tests read it.
#[allow(dead_code)]
pub const PNG: &[u8] = include_bytes!("../fixtures/marker.png");

fn floats(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
    values.into_iter().flat_map(f32::to_le_bytes).collect()
}

/// A unit cube with 8 shared corners and every extra an export tends to carry.
pub fn cube() -> (Value, Vec<u8>) {
    let corners: Vec<[f32; 3]> = (0..8).map(|i| std::array::from_fn(|a| ((i >> a) & 1) as f32)).collect();
    let faces: [[u16; 4]; 6] = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let indices: Vec<u16> = faces.iter().flat_map(|f| [f[0], f[1], f[2], f[0], f[2], f[3]]).collect();
    let mut bin = Vec::new();
    let mut views = Vec::new();
    let mut add = |data: Vec<u8>| {
        views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": data.len()}));
        bin.extend(data);
        bin.resize(bin.len().next_multiple_of(4), 0);
    };
    add(floats(corners.iter().flatten().copied()));
    add(floats((0..8).flat_map(|_| [0.0, 1.0, 0.0])));
    add(floats((0..16).map(|i| (i % 2) as f32)));
    add(floats((0..8).flat_map(|_| [1.0, 0.0, 0.0, 1.0])));
    add((0..32).flat_map(|_| u16::MAX.to_le_bytes()).collect());
    add(floats((0..16).map(|_| 0.5)));
    add(indices.iter().flat_map(|i| i.to_le_bytes()).collect());
    let document = json!({
        "asset": {"version": "2.0", "generator": "hand-written test file"},
        "extensionsUsed": ["KHR_materials_specular", "KHR_lights_punctual"],
        "extensions": {"KHR_lights_punctual": {"lights": [{"type": "point"}]}},
        "scene": 0,
        "scenes": [{"name": "Scene", "nodes": [0, 1, 2]}],
        "nodes": [
            {"name": "Cube", "mesh": 0},
            {"name": "Camera", "camera": 0},
            {"name": "Light", "extensions": {"KHR_lights_punctual": {"light": 0}}},
        ],
        "cameras": [{"name": "Camera", "type": "perspective", "perspective": {"yfov": 0.4, "znear": 0.1}}],
        "materials": [{
            "name": "Material",
            "doubleSided": true,
            "extensions": {"KHR_materials_specular": {"specularFactor": 0}},
            "normalTexture": {"index": 1},
            "emissiveFactor": [0, 0, 0],
            "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "metallicFactor": 0, "roughnessFactor": 0.5},
        }],
        "meshes": [{"name": "Cube", "primitives": [{
            "attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2, "TANGENT": 3, "COLOR_0": 4, "TEXCOORD_1": 5},
            "indices": 6,
            "material": 0,
        }]}],
        "textures": [{"sampler": 0, "source": 0}, {"sampler": 0, "source": 1}],
        "images": [
            {"mimeType": "image/png", "name": "color", "uri": "color.png"},
            {"mimeType": "image/jpeg", "name": "normal", "uri": "normal.jpg"},
        ],
        "samplers": [{"magFilter": 9729, "minFilter": 9987}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 8, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 1]},
            {"bufferView": 1, "componentType": 5126, "count": 8, "type": "VEC3"},
            {"bufferView": 2, "componentType": 5126, "count": 8, "type": "VEC2"},
            {"bufferView": 3, "componentType": 5126, "count": 8, "type": "VEC4"},
            {"bufferView": 4, "componentType": 5123, "normalized": true, "count": 8, "type": "VEC4"},
            {"bufferView": 5, "componentType": 5126, "count": 8, "type": "VEC2"},
            {"bufferView": 6, "componentType": 5123, "count": 36, "type": "SCALAR"},
        ],
        "bufferViews": views,
        "buffers": [{"uri": "cube.bin", "byteLength": bin.len()}],
    });
    (document, bin)
}

pub fn bytes(document: &Value) -> Vec<u8> {
    document.to_string().into_bytes()
}
