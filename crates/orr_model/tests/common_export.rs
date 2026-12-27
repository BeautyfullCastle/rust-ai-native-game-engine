//! The lenient import: what it accepts, what it notes and what it still refuses.
#![cfg(feature = "import")]
#![allow(clippy::float_arithmetic)]
#[path = "common/export_fixture.rs"]
mod fixture;

use orr_model::import::{self, common, ImportNote, Item, MaterialMap, Owner};
use orr_model::{Error, ScalarFactors, StaticModel};
use serde_json::{json, Value};

/// Serves only the buffer and the base color image; any other request fails the test.
fn lenient(document: &Value, bin: &[u8]) -> Result<(StaticModel, Vec<ImportNote>), Error> {
    common::import_with_resolver("cube.gltf", &fixture::bytes(document), |uri| match uri {
        "cube.bin" => Ok(bin.to_vec()),
        "color.png" => Ok(fixture::PNG.to_vec()),
        other => panic!("unexpected read of {other}"),
    })
}

fn refused(edit: impl FnOnce(&mut Value, &mut Vec<u8>)) -> String {
    let (mut document, mut bin) = fixture::cube();
    edit(&mut document, &mut bin);
    lenient(&document, &bin).unwrap_err().to_string()
}

fn item(index: usize, name: &str) -> Item {
    Item { index, name: Some(name.into()) }
}

#[test]
fn a_common_export_is_read_and_every_change_is_noted() {
    let (document, bin) = fixture::cube();
    let strict = import::import_with_resolver("cube.gltf", &fixture::bytes(&document), |_| Ok(bin.clone()));
    assert!(strict.unwrap_err().to_string().starts_with("glTF subset: unknown field"));

    let (model, notes) = lenient(&document, &bin).unwrap();
    let source = model.source();
    assert_eq!((source.primitives[0].vertices.len(), source.primitives[0].indices.len()), (8, 36));
    assert_eq!(source.images.len(), 1);
    assert!(source.materials[0].linear_filter);
    assert_eq!(source.dependencies.len(), 3);

    let material = item(0, "Material");
    let cube = item(0, "Cube");
    let attribute = |attribute: &str| ImportNote::AttributeIgnored { mesh: cube.clone(), primitive: 0, attribute: attribute.into() };
    let extension = |name: &str, owner| ImportNote::ExtensionIgnored { extension: name.into(), owner };
    let part = |array, item| Owner::Part { array, item };
    for expected in [
        ImportNote::CameraIgnored { camera: item(0, "Camera") },
        ImportNote::DoubleSided { material: material.clone() },
        ImportNote::MaterialMapIgnored { material: material.clone(), map: MaterialMap::Normal },
        ImportNote::ScalarFactorsKept { material: material.clone(), metallic: 0.0, roughness: 0.5 },
        ImportNote::ImageIgnored { image: item(1, "normal") },
        ImportNote::SamplerApproximated { sampler: Item { index: 0, name: None } },
        extension("KHR_lights_punctual", Owner::Document),
        extension("KHR_lights_punctual", part("nodes", item(2, "Light"))),
        extension("KHR_materials_specular", part("materials", material.clone())),
        attribute("COLOR_0"),
        attribute("TANGENT"),
        attribute("TEXCOORD_1"),
    ] {
        assert!(notes.contains(&expected), "{expected:?} missing in {notes:#?}");
    }
    assert_eq!(notes.len(), 12, "{notes:#?}");
    assert!(notes.iter().all(|note| !note.affects_shape()));
}

#[test]
fn a_missing_material_and_pbr_defaults_are_noted() {
    let (mut document, bin) = fixture::cube();
    let primitive = &mut document["meshes"][0]["primitives"][0];
    primitive.as_object_mut().unwrap().remove("material");
    document["materials"][0].as_object_mut().unwrap().remove("pbrMetallicRoughness");
    let (model, notes) = lenient(&document, &bin).unwrap();
    assert_eq!(model.source().materials.len(), 2);
    assert_eq!(model.source().primitives[0].material, 1);
    assert!(notes.contains(&ImportNote::DefaultMaterial { mesh: item(0, "Cube"), primitive: 0 }));
    assert!(notes.contains(&ImportNote::ScalarFactorsKept { material: item(0, "Material"), metallic: 1.0, roughness: 1.0 }));
    // The authored material takes the glTF defaults; the appended white one stays diffuse.
    assert_eq!(model.source().materials[0].scalar, Some(ScalarFactors { metallic: 1.0, roughness: 1.0 }));
    assert_eq!(model.source().materials[1].scalar, None);
}

#[test]
fn scalar_factors_are_carried_into_the_cooked_model() {
    let factors = |metallic: f64, roughness: f64| {
        let (mut document, bin) = fixture::cube();
        let pbr = &mut document["materials"][0]["pbrMetallicRoughness"];
        pbr["metallicFactor"] = json!(metallic);
        pbr["roughnessFactor"] = json!(roughness);
        lenient(&document, &bin).unwrap()
    };
    let (model, notes) = factors(0.8, 0.3);
    let carried = Some(ScalarFactors { metallic: 0.8, roughness: 0.3 });
    assert_eq!(model.source().materials[0].scalar, carried);
    let note = ImportNote::ScalarFactorsKept { material: item(0, "Material"), metallic: 0.8, roughness: 0.3 };
    assert!(notes.contains(&note), "{notes:#?}");
    assert!(!notes.iter().any(|n| matches!(n, ImportNote::Metallic { .. } | ImportNote::Roughness { .. })));
    assert_eq!(StaticModel::from_bytes(&model.to_bytes().unwrap()).unwrap().source().materials[0].scalar, carried);

    // Diffuse factors add nothing to the cooked file.
    let (model, notes) = factors(0.0, 1.0);
    assert_eq!(model.source().materials[0].scalar, None);
    assert!(!String::from_utf8(model.to_bytes().unwrap()).unwrap().contains("scalar"));
    assert!(!notes.iter().any(|n| matches!(n, ImportNote::ScalarFactorsKept { .. })));

    // Out of range factors are not carried, and the replacement is noted.
    let (model, notes) = factors(1.5, 0.3);
    assert_eq!(model.source().materials[0].scalar, None);
    assert!(notes.contains(&ImportNote::Metallic { material: item(0, "Material"), factor: 1.5 }));
    assert!(notes.contains(&ImportNote::Roughness { material: item(0, "Material"), factor: 0.3 }));

    let mut source = factors(0.8, 0.3).0.source().clone();
    source.materials[0].scalar = Some(ScalarFactors { metallic: f32::NAN, roughness: 0.3 });
    assert!(StaticModel::new(source).is_err());
}

#[test]
fn factors_beside_a_metallic_roughness_texture_are_not_kept() {
    let (mut document, bin) = fixture::cube();
    let pbr = document["materials"][0]["pbrMetallicRoughness"].as_object_mut().unwrap();
    pbr.remove("metallicFactor");
    pbr.remove("roughnessFactor");
    pbr.insert("metallicRoughnessTexture".into(), json!({"index": 1}));
    let (model, notes) = lenient(&document, &bin).unwrap();
    let material = item(0, "Material");
    assert_eq!(model.source().materials[0].scalar, None);
    assert!(!notes.iter().any(|n| matches!(n, ImportNote::ScalarFactorsKept { .. })), "{notes:#?}");
    for expected in [
        ImportNote::MaterialMapIgnored { material: material.clone(), map: MaterialMap::MetallicRoughness },
        ImportNote::Metallic { material: material.clone(), factor: 1.0 },
    ] {
        assert!(notes.contains(&expected), "{expected:?} missing in {notes:#?}");
    }
}

#[test]
fn shape_changes_and_unknown_fields_are_refused() {
    let required = |name: &'static str| {
        refused(move |d, _| {
            d["extensionsUsed"] = json!([name]);
            d["extensionsRequired"] = json!([name]);
        })
    };
    for name in ["KHR_draco_mesh_compression", "EXT_meshopt_compression", "KHR_mesh_quantization", "KHR_materials_unlit"] {
        assert!(required(name).contains(name));
    }
    let second_uv = refused(|d, _| d["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["texCoord"] = json!(1));
    assert!(second_uv.contains("\"Material\"") && second_uv.contains("UV map 1"), "{second_uv}");
    let lines = refused(|d, _| d["meshes"][0]["primitives"][0]["mode"] = json!(1));
    assert!(lines.contains("\"Cube\"") && lines.contains("points and lines"), "{lines}");
    let mask = refused(|d, _| d["materials"][0]["alphaMode"] = json!("MASK"));
    assert!(mask.contains("\"Material\"") && mask.contains("MASK"), "{mask}");
    let morph = refused(|d, _| {
        d["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION": 0}]);
        d["meshes"][0]["weights"] = json!([0.5]);
    });
    assert!(morph.contains("morph targets") && morph.contains("\"Cube\""), "{morph}");
    assert!(refused(|d, _| d["skins"] = json!([{"joints": [1]}])).contains("skins"));
    assert!(refused(|d, _| d["nodes"][0]["weight"] = json!(1)).contains("unknown field"));
    assert!(refused(|d, _| d["nodes"][0]["extensions"] = json!({"VENDOR_x": {}})).contains("not listed"));
    assert!(refused(|d, _| d["materials"][0]["normalTexture"] = json!({"index": 9})).contains("out of range"));
    assert!(refused(|d, _| d["meshes"][0]["primitives"][0]["attributes"]["TANGENT"] = json!(99)).contains("out of range"));
    assert!(refused(|d, _| d["nodes"][1]["camera"] = json!(3)).contains("out of range"));
}

#[test]
fn morph_targets_at_weight_zero_are_noted() {
    let (mut document, bin) = fixture::cube();
    document["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION": 0}]);
    document["meshes"][0]["weights"] = json!([0]);
    let (_, notes) = lenient(&document, &bin).unwrap();
    assert!(notes.contains(&ImportNote::MorphTargetsIgnored { mesh: item(0, "Cube") }));
}

#[test]
fn a_repeated_key_is_refused() {
    let (document, bin) = fixture::cube();
    let text = document.to_string().replacen("\"scene\":0", "\"scene\":0,\"scene\":0", 1);
    let result = common::import_with_resolver("cube.gltf", text.as_bytes(), |_| Ok(bin.clone()));
    assert!(result.unwrap_err().to_string().contains("duplicate field"));
}

#[test]
fn the_safety_limits_hold() {
    for uri in ["../cube.bin", "/cube.bin", "C:/cube.bin", "https://host/cube.bin", "a\\cube.bin", "cube.bin?x", "a//cube.bin"] {
        let message = refused(|d, _| d["buffers"][0]["uri"] = json!(uri));
        assert!(message.contains("relative asset path"), "{uri}: {message}");
    }
    assert!(refused(|d, _| d["buffers"][0]["uri"] = json!("my%20cube.bin")).contains("percent-encoded"));
    assert!(refused(|d, _| d["images"][0]["uri"] = json!("%2e%2e/color.png")).contains("percent-encoded"));
    assert!(refused(|d, _| d["images"][0]["uri"] = json!("../color.png")).contains("relative asset path"));
    assert!(refused(|d, _| d["accessors"][0]["count"] = json!(750_001)).contains("accessor count"));
    assert!(refused(|d, _| d["accessors"][3]["count"] = json!(9)).contains("outside buffer view"));
    assert!(refused(|_, bin| bin[..4].copy_from_slice(&f32::NAN.to_le_bytes())).contains("nonfinite"));
    assert!(refused(|_, bin| {
        let start = bin.len() - 72;
        bin[start..start + 2].copy_from_slice(&200u16.to_le_bytes());
    })
    .contains("index out of bounds"));
    assert!(refused(|d, _| d["nodes"][0]["children"] = json!([0])).contains("cycle"));
    assert!(refused(|d, _| d["nodes"] = json!(vec![json!({}); 1025])).contains("budget"));
    assert!(refused(|d, _| {
        let chain: Vec<_> = (0..70).map(|i| if i < 69 { json!({"children": [i + 1]}) } else { json!({"mesh": 0}) }).collect();
        d["nodes"] = json!(chain);
        d["scenes"][0]["nodes"] = json!([0]);
    })
    .contains("depth"));
    let huge = " ".repeat(4 * 1024 * 1024 + 1) + "{}";
    let result = common::import_with_resolver("cube.gltf", huge.as_bytes(), |_| panic!("nothing to read"));
    assert!(result.unwrap_err().to_string().contains("JSON exceeds byte budget"));
}

/// Every truncation and every single replaced value must return, not panic.
#[test]
fn damaged_files_do_not_panic() {
    let (document, bin) = fixture::cube();
    let text = document.to_string();
    for end in 0..text.len() {
        let _ = common::import_with_resolver("cube.gltf", &text.as_bytes()[..end], |_| Ok(bin.clone()));
    }
    let mut paths = Vec::new();
    pointers(&document, String::new(), &mut paths);
    for path in paths {
        for value in [json!(null), json!(-1), json!(u64::MAX), json!("x"), json!([]), json!({}), json!(1.0e39)] {
            let mut damaged = document.clone();
            *damaged.pointer_mut(&path).unwrap() = value;
            let _ = common::import_with_resolver("cube.gltf", &fixture::bytes(&damaged), |_| Ok(bin.clone()));
            let _ = import::geometry::read_with_resolver("cube.gltf", &fixture::bytes(&damaged), |_| Ok(bin.clone()));
        }
    }
}

fn pointers(value: &Value, path: String, out: &mut Vec<String>) {
    let children: Vec<(String, &Value)> = match value {
        Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), v)).collect(),
        Value::Array(list) => list.iter().enumerate().map(|(i, v)| (i.to_string(), v)).collect(),
        _ => Vec::new(),
    };
    for (key, child) in children {
        let next = format!("{path}/{key}");
        out.push(next.clone());
        pointers(child, next, out);
    }
}
