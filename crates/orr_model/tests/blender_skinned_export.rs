//! Skinned models that Blender itself exported (`fixtures/blender/generate.py`), through the lenient animated import.
#![cfg(all(feature = "import", feature = "import-jpeg", feature = "animation"))]
#![allow(clippy::float_arithmetic)]
use orr_model::animation::{AnimatedModel, Pose};
use orr_model::animation_import::{self, common};
use orr_model::import::{ImportNote, Item, MaterialMap};
use orr_model::{Error, ScalarFactors};
use serde_json::{json, Value};

const PLAIN: [&[u8]; 2] =
    [include_bytes!("fixtures/blender/skinned-4.0.glb"), include_bytes!("fixtures/blender/skinned-5.3.glb")];
const TEXTURED: [&[u8]; 2] =
    [include_bytes!("fixtures/blender/skinned-textured-4.0.glb"), include_bytes!("fixtures/blender/skinned-textured-5.3.glb")];

fn no_files(uri: &str) -> Result<Vec<u8>, Error> {
    panic!("a .glb holds everything, asked for {uri}")
}

fn read(file: &[u8]) -> Result<(AnimatedModel, Vec<ImportNote>), Error> {
    common::import_with_resolver("model.glb", file, no_files)
}

/// The same file with its JSON changed.
fn edited(file: &[u8], edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let length = u32::from_le_bytes(file[12..16].try_into().unwrap()) as usize;
    let mut document: Value = serde_json::from_slice(&file[20..20 + length]).unwrap();
    edit(&mut document);
    let mut text = serde_json::to_vec(&document).unwrap();
    text.resize(text.len().next_multiple_of(4), b' ');
    let rest = &file[20 + length..];
    let mut glb = b"glTF".to_vec();
    for word in [2, (20 + text.len() + rest.len()) as u32, text.len() as u32, 0x4E4F_534A] {
        glb.extend(u32::to_le_bytes(word));
    }
    glb.extend(text);
    glb.extend(rest);
    glb
}

/// Lowest and highest corner of the skinned cylinder.
fn bounds(model: &AnimatedModel, pose: &Pose) -> ([f32; 3], [f32; 3]) {
    let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
    for primitive in &model.source().primitives {
        let palette = &pose.skin_matrices()[primitive.skin.unwrap() as usize];
        for vertex in &primitive.vertices {
            let p = vertex.vertex.position;
            for axis in 0..3 {
                let moved: f32 = (0..4)
                    .map(|slot| {
                        let m = palette[vertex.joints[slot] as usize];
                        vertex.weights[slot] * (m[0][axis] * p[0] + m[1][axis] * p[1] + m[2][axis] * p[2] + m[3][axis])
                    })
                    .sum();
                low[axis] = low[axis].min(moved);
                high[axis] = high[axis].max(moved);
            }
        }
    }
    (low, high)
}

fn assert_near(found: [f32; 3], expected: [f32; 3]) {
    assert!(found.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1.0e-4), "{found:?} is not {expected:?}");
}

/// The cylinder stands from 0 to 2; at the end the top half has turned 90 degrees around the joint at 1.
fn assert_bends(model: &AnimatedModel) {
    let clip = model.source().clips.iter().position(|clip| clip.name == "ArmatureAction").unwrap() as u32;
    let (low, high) = bounds(model, &model.sample_clip(clip, 0.0).unwrap());
    assert_near(low, [-0.25, 0.0, -0.25]);
    assert_near(high, [0.25, 2.0, 0.25]);
    let end = model.clip_duration(clip).unwrap();
    assert!((end - 25.0 / 24.0).abs() < 1.0e-4, "{end}");
    let (low, high) = bounds(model, &model.sample_clip(clip, end).unwrap());
    assert_near(low, [-0.25, 0.0, -0.25]);
    assert_near(high, [0.25, 1.25, 1.0]);
}

#[test]
fn a_default_skinned_export_keeps_its_skeleton_and_clip() {
    for file in PLAIN {
        assert!(animation_import::import_with_resolver("model.glb", file, no_files).is_err(), "the strict import stays strict");
        let (model, notes) = read(file).unwrap();
        assert_bends(&model);
        assert_eq!((model.source().clips.len(), model.source().skins[0].joints.len()), (1, 2));
        assert_eq!(model.source().materials[0].scalar, Some(ScalarFactors { metallic: 0.0, roughness: 0.5 }));
        assert!(notes.contains(&ImportNote::DoubleSided { material: Item { index: 0, name: Some("Paint".into()) } }), "{notes:#?}");
        assert_eq!(notes.len(), 2, "{notes:#?}");
        // The cooked form is what a package holds.
        let cooked = AnimatedModel::from_bytes(&model.to_bytes().unwrap()).unwrap();
        assert_eq!(cooked.source(), model.source());
    }
}

#[test]
fn a_textured_skinned_export_keeps_its_shape_key_and_notes_the_rest() {
    for file in TEXTURED {
        let (model, notes) = read(file).unwrap();
        assert_bends(&model);
        let source = model.source();
        let [image] = source.images.as_slice() else { panic!("only the base color image is read") };
        assert_eq!((image.width, image.height), (8, 8));
        assert!(image.rgba8[1] > 200 && image.rgba8[0] < 60, "{:?}", &image.rgba8[..4]);
        assert_eq!((source.clips.len(), source.morph.primitives.len(), source.morph.channels.len()), (2, 1, 1));
        assert_eq!(source.morph.channels[0].weights.last(), Some(&1.0));
        let noted = |test: fn(&ImportNote) -> bool| assert!(notes.iter().any(test), "{notes:#?}");
        noted(|note| matches!(note, ImportNote::DoubleSided { .. }));
        noted(|note| matches!(note, ImportNote::MaterialMapIgnored { map: MaterialMap::Normal, .. }));
        noted(|note| matches!(note, ImportNote::AttributeIgnored { attribute, .. } if attribute == "TEXCOORD_1"));
        noted(|note| matches!(note, ImportNote::ExtensionIgnored { extension, .. } if extension == "KHR_lights_punctual"));
        noted(|note| matches!(note, ImportNote::SamplerApproximated { .. }));
        assert!(!notes.iter().any(|note| matches!(
            note,
            ImportNote::AnimationIgnored { .. } | ImportNote::MorphTargetsIgnored { .. } | ImportNote::SkinRestPose { .. }
        )), "{notes:#?}");
    }
}

/// On a file that both read, only the notes differ.
#[test]
fn a_strict_file_reads_the_same() {
    for file in PLAIN {
        let strict = edited(file, |document| {
            let material = &mut document["materials"][0];
            material.as_object_mut().unwrap().remove("doubleSided");
            material["pbrMetallicRoughness"]["roughnessFactor"] = json!(1);
        });
        let expected = animation_import::import_with_resolver("model.glb", &strict, no_files).unwrap();
        let (model, notes) = read(&strict).unwrap();
        assert_eq!(model.source(), expected.source());
        assert_eq!(notes, []);
    }
}

#[test]
fn unused_vertex_data_is_noted() {
    let file = edited(TEXTURED[0], |document| {
        let primitive = &mut document["meshes"][0]["primitives"][0];
        primitive["attributes"]["COLOR_0"] = json!(5);
        primitive["targets"][0]["TANGENT"] = json!(7);
    });
    let (model, notes) = read(&file).unwrap();
    assert_eq!(model.source().morph.primitives[0].targets.len(), 1);
    for expected in ["COLOR_0", "morph target TANGENT"] {
        assert!(notes.iter().any(|note| matches!(note, ImportNote::AttributeIgnored { attribute, .. } if attribute == expected)), "{notes:#?}");
    }
}

#[test]
fn what_would_change_the_motion_or_shape_is_still_refused() {
    let refused = |edit: fn(&mut Value), expected: &str| {
        let message = read(&edited(PLAIN[0], edit)).unwrap_err().to_string();
        assert!(message.contains(expected), "{message}");
    };
    refused(|d| d["meshes"][0]["primitives"][0]["attributes"]["JOINTS_1"] = json!(3), "more than 4 joint influences");
    refused(|d| d["materials"][0]["alphaMode"] = json!("BLEND"), "alpha mode");
    refused(|d| d["nodes"][1]["scale"] = json!([-1, 1, 1]), "scale must be positive");
    refused(|d| d["animations"] = json!([]), "must not be empty");
    refused(
        |d| {
            d["extensionsUsed"] = json!(["KHR_animation_pointer"]);
            d["animations"][0]["channels"][0]["target"] = json!({"path": "pointer", "extensions": {"KHR_animation_pointer": {"pointer": "/nodes/0/scale"}}});
        },
        "extensions",
    );
    refused(|d| d["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION": 0, "TANGENT": 99}]), "morph target index out of range");
}

#[test]
fn a_file_without_clips_is_read() {
    let file = edited(PLAIN[0], |document| {
        document.as_object_mut().unwrap().remove("animations");
    });
    let (model, _) = read(&file).unwrap();
    assert!(model.source().clips.is_empty());
}

/// The file with one chain of `bones` and `clips`, each with the three tracks per bone that Blender writes.
fn rig(bones: usize, clips: usize) -> Vec<u8> {
    edited(PLAIN[0], |document| {
        // Node 0 is the upper bone and node 1 the lower one; the chain goes on from the upper.
        let mut joints = vec![1, 0];
        let nodes = document["nodes"].as_array_mut().unwrap();
        while joints.len() < bones {
            let next = nodes.len();
            nodes[*joints.last().unwrap()]["children"] = json!([next]);
            nodes.push(json!({"name": format!("Bone {next}"), "translation": [0, 0.01, 0]}));
            joints.push(next);
        }
        document["skins"][0].as_object_mut().unwrap().remove("inverseBindMatrices");
        document["skins"][0]["joints"] = json!(joints);
        let accessors = document["accessors"].as_array_mut().unwrap();
        let mut animations = Vec::new();
        for clip in 0..clips {
            let (mut channels, mut samplers) = (Vec::new(), Vec::new());
            for joint in &joints {
                for (path, output) in [("translation", 8), ("rotation", 9), ("scale", 10)] {
                    channels.push(json!({"sampler": samplers.len(), "target": {"node": joint, "path": path}}));
                    samplers.push(json!({"input": 7, "output": accessors.len(), "interpolation": "STEP"}));
                    accessors.push(accessors[output].clone());
                }
            }
            animations.push(json!({"name": format!("Clip {clip}"), "channels": channels, "samplers": samplers}));
        }
        document["animations"] = json!(animations);
    })
}

#[test]
fn characters_with_many_bones_and_clips_are_read() {
    for (bones, clips) in [(20, 20), (65, 1), (65, 32), (128, 32)] {
        let (model, _) = read(&rig(bones, clips)).unwrap_or_else(|error| panic!("{bones} bones, {clips} clips: {error}"));
        let source = model.source();
        assert_eq!((source.skins[0].joints.len(), source.clips.len()), (bones, clips));
        assert!(source.clips.iter().all(|clip| clip.channels.len() == bones * 3));
        assert_eq!(model.sample_clip(clips as u32 - 1, 0.5).unwrap().skin_matrices()[0].len(), bones);
        let cooked = AnimatedModel::from_bytes(&model.to_bytes().unwrap()).unwrap();
        assert_eq!(cooked.source(), source);
    }
}

#[test]
fn a_file_over_a_limit_names_the_count_and_the_limit() {
    let refused = |file: Vec<u8>, expected: &str| {
        let message = read(&file).unwrap_err().to_string();
        assert!(message.contains(expected), "{message}");
    };
    refused(rig(129, 1), "skin 0 joint budget exceeded: 129, the limit is 128");
    refused(rig(2, 33), "animation budget exceeded: 33, the limit is 32");
    let with_accessors = |count: usize| {
        edited(PLAIN[0], |document| {
            let accessors = document["accessors"].as_array_mut().unwrap();
            let extra = accessors[8].clone();
            accessors.resize(count, extra);
        })
    };
    assert!(read(&with_accessors(16 * 1024)).is_ok());
    refused(with_accessors(16 * 1024 + 1), "glTF accessor budget exceeded: 16385, the limit is 16384");
    // Track data is what needs the room; a static model keeps the smaller limit.
    let error = orr_model::import::import_with_resolver("model.glb", &with_static_accessors(1025), no_files).unwrap_err().to_string();
    assert!(error.contains("glTF accessor budget exceeded: 1025, the limit is 1024"), "{error}");
}

fn with_static_accessors(count: usize) -> Vec<u8> {
    edited(PLAIN[0], |document| {
        for key in ["skins", "animations"] {
            document.as_object_mut().unwrap().remove(key);
        }
        for node in document["nodes"].as_array_mut().unwrap() {
            node.as_object_mut().unwrap().remove("skin");
        }
        let accessors = document["accessors"].as_array_mut().unwrap();
        let extra = accessors[8].clone();
        accessors.resize(count, extra);
    })
}
