//! Geometry-only reading.
#![cfg(feature = "import")]
#![allow(clippy::float_arithmetic)]
#[path = "common/export_fixture.rs"]
mod fixture;

use orr_model::import::geometry::{self, Geometry};
use orr_model::import::ImportNote;
use orr_model::Error;
use serde_json::{json, Value};

/// Serves only the buffer, so reading any image fails the test.
fn read(document: &Value, bin: &[u8]) -> Result<Geometry, Error> {
    geometry::read_with_resolver("cube.gltf", &fixture::bytes(document), |uri| {
        assert_eq!(uri, "cube.bin");
        Ok(bin.to_vec())
    })
}

fn refused(edit: impl FnOnce(&mut Value, &mut Vec<u8>)) -> String {
    let (mut document, mut bin) = fixture::cube();
    edit(&mut document, &mut bin);
    read(&document, &bin).unwrap_err().to_string()
}

#[test]
fn materials_images_normals_and_uvs_do_not_matter() {
    let (mut document, bin) = fixture::cube();
    document["meshes"][0]["primitives"][0]["attributes"] = json!({"POSITION": 0});
    document["meshes"][0]["primitives"][0]["material"] = json!(42);
    document["materials"][0]["alphaMode"] = json!("BLEND");
    document["images"][0]["uri"] = json!("../outside%20the%20folder.jpg");
    document["extensionsUsed"] = json!(["KHR_materials_specular", "KHR_lights_punctual", "KHR_texture_basisu"]);
    document["extensionsRequired"] = json!(["KHR_texture_basisu"]);
    let geometry = read(&document, &bin).unwrap();
    assert_eq!(geometry.primitives.len(), 1);
    assert_eq!(geometry.primitives[0].positions.len(), 8);
    assert!(geometry.notes.iter().all(|note| !note.affects_shape()), "{:#?}", geometry.notes);
}

#[test]
fn node_transforms_and_morph_weights_shape_the_positions() {
    let (mut document, bin) = fixture::cube();
    document["nodes"][0] = json!({"children": [3], "translation": [10, 0, 0]});
    document["nodes"].as_array_mut().unwrap().push(json!({"mesh": 0, "scale": [2, 1, 1]}));
    document["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION": 0}]);
    document["meshes"][0]["weights"] = json!([1]);
    let geometry = read(&document, &bin).unwrap();
    let primitive = &geometry.primitives[0];
    assert_eq!(primitive.transform[0][0], 2.0);
    assert_eq!(primitive.transform[3][0], 10.0);
    assert_eq!(primitive.positions[7], [2.0, 2.0, 2.0]);
    assert!(geometry.notes.iter().any(|n| matches!(n, ImportNote::MorphTargetsApplied { .. }) && n.affects_shape()));
}

#[test]
fn what_would_change_the_shape_is_refused_by_name() {
    for name in ["KHR_draco_mesh_compression", "EXT_meshopt_compression", "KHR_mesh_quantization"] {
        let message = refused(|d, _| {
            d["extensionsUsed"] = json!([name]);
            d["extensionsRequired"] = json!([name]);
        });
        assert!(message.contains(name), "{message}");
    }
    let instanced = refused(|d, _| {
        d["extensionsUsed"] = json!(["EXT_mesh_gpu_instancing"]);
        d.as_object_mut().unwrap().remove("extensions");
        d["materials"][0].as_object_mut().unwrap().remove("extensions");
        d["nodes"][2]["extensions"] = json!({"EXT_mesh_gpu_instancing": {"attributes": {}}});
    });
    assert!(instanced.contains("EXT_mesh_gpu_instancing"), "{instanced}");
    assert!(refused(|d, _| d["meshes"][0]["primitives"][0]["mode"] = json!(1)).contains("points and lines"));
}

#[test]
fn the_safety_limits_hold() {
    assert!(refused(|d, _| d["buffers"][0]["uri"] = json!("../cube.bin")).contains("relative asset path"));
    assert!(refused(|d, _| d["buffers"][0]["uri"] = json!("a%2fb.bin")).contains("percent-encoded"));
    assert!(refused(|d, _| d["accessors"][0]["max"] = json!([0.5, 1, 1])).contains("POSITION bounds"));
    assert!(refused(|d, _| d["accessors"][6]["count"] = json!(39)).contains("outside buffer view"));
    assert!(refused(|d, _| d["nodes"][0]["children"] = json!([0])).contains("cycle"));
    assert!(refused(|d, _| d["nodes"][0]["translation"] = json!([2.0e6, 0, 0])).contains("out-of-range"));
    assert!(refused(|_, bin| bin[..4].copy_from_slice(&f32::INFINITY.to_le_bytes())).contains("nonfinite"));
    let many = refused(|d, _| {
        let node = json!({"mesh": 0});
        d["nodes"] = json!(vec![node; 1024]);
        d["scenes"][0]["nodes"] = json!((0..1024).collect::<Vec<_>>());
        let primitive = d["meshes"][0]["primitives"][0].clone();
        d["meshes"][0]["primitives"] = json!(vec![primitive; 2]);
    });
    assert!(many.contains("expanded geometry budget"), "{many}");
}

#[cfg(feature = "animation")]
#[test]
fn a_skinned_model_is_read_in_its_rest_pose() {
    let bytes = include_bytes!("fixtures/animated_strip.glb");
    let none = |_: &str| -> Result<Vec<u8>, Error> { panic!("embedded file") };
    let animated = orr_model::animation_import::import_with_resolver("strip.glb", bytes, none).unwrap();
    let expected = animated.deform(&animated.rest_pose().unwrap()).unwrap();
    let geometry = geometry::read_with_resolver("strip.glb", bytes, none).unwrap();
    assert!(geometry.notes.iter().any(|note| matches!(note, ImportNote::SkinRestPose { .. })));
    assert_eq!(geometry.primitives.len(), expected.len());
    for (read, deformed) in geometry.primitives.iter().zip(&expected) {
        for (position, vertex) in read.positions.iter().zip(&deformed.vertices) {
            let world: [f32; 3] = std::array::from_fn(|r| {
                (0..3).map(|c| read.transform[c][r] * position[c]).sum::<f32>() + read.transform[3][r]
            });
            assert!(world.iter().zip(vertex.position).all(|(a, b)| (a - b).abs() < 1.0e-5), "{world:?} {:?}", vertex.position);
        }
    }
}
