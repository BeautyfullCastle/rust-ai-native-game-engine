//! `orr hull` as a child process: no host runs, everything is written under a temporary folder.
// Test harness: the clippy rules of sim code do not apply.
#![allow(clippy::disallowed_types, clippy::float_arithmetic)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use orr_ecs::{ComponentRegistryBuilder, Frame};
use orr_fp::{FPVec3, FP};
use orr_physics3d::{
    init, is_asleep, register, spawn_body, step, Body, Collider, Hull, HullSet, PhysicsConfig, Scratch, Shape, MAX_HULL_FACES,
    MAX_HULL_VERTICES,
};
use serde_json::{json, Value};

const ORR: &str = env!("CARGO_BIN_EXE_orr");

/// `orr` with a host address that nothing listens on, so any connection attempt fails with exit 3.
fn orr(cwd: &Path, args: &[&str]) -> Output {
    Command::new(ORR).current_dir(cwd).env("ORR_ERP", "ws://127.0.0.1:1").args(args).output().expect("spawn orr")
}

/// Runs `orr hull` with `--json` and returns the report.
fn hull(cwd: &Path, args: &[&str]) -> Value {
    let out = orr(cwd, &[&["hull", "--json"], args].concat());
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).expect("JSON report")
}

fn failure(cwd: &Path, args: &[&str]) -> (i32, String) {
    let out = orr(cwd, args);
    (out.status.code().expect("exit code"), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// Writes `<name>.gltf` and `<name>.bin`: one non-indexed mesh of `positions` on a node with `node` fields.
fn write_model(folder: &Path, name: &str, mut positions: Vec<[f32; 3]>, node: Value) -> String {
    positions.resize(positions.len().next_multiple_of(3), positions[0]);
    let normals = vec![[0.0f32, 1.0, 0.0]; positions.len()];
    let bytes: Vec<u8> = positions.iter().chain(&normals).flatten().flat_map(|part| part.to_le_bytes()).collect();
    let bound = |pick: fn(f32, f32) -> f32| -> [f32; 3] { std::array::from_fn(|axis| positions.iter().map(|p| p[axis]).reduce(pick).unwrap()) };
    let half = bytes.len() / 2;
    let mut mesh_node = node;
    mesh_node["mesh"] = json!(0);
    let document = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"uri": format!("{name}.bin"), "byteLength": bytes.len()}],
        "bufferViews": [{"buffer": 0, "byteLength": half}, {"buffer": 0, "byteOffset": half, "byteLength": half}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": positions.len(), "type": "VEC3", "min": bound(f32::min), "max": bound(f32::max)},
            {"bufferView": 1, "componentType": 5126, "count": positions.len(), "type": "VEC3"},
        ],
        "materials": [{"pbrMetallicRoughness": {"metallicFactor": 0, "roughnessFactor": 1}}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1}, "material": 0}]}],
        "nodes": [mesh_node],
        "scenes": [{"nodes": [0]}],
    });
    fs::write(folder.join(format!("{name}.bin")), bytes).unwrap();
    fs::write(folder.join(format!("{name}.gltf")), document.to_string()).unwrap();
    format!("{name}.gltf")
}

/// `count` points spread evenly over a sphere of radius 1.
fn sphere(count: usize) -> Vec<[f32; 3]> {
    (0..count)
        .map(|index| {
            let height = 1.0 - 2.0 * (index as f32 + 0.5) / count as f32;
            let ring = (1.0 - height * height).sqrt();
            let turn = 2.399_963 * index as f32;
            [ring * turn.cos(), height, ring * turn.sin()]
        })
        .collect()
}

fn corners(half: [f32; 3]) -> Vec<[f32; 3]> {
    (0..8).map(|index| std::array::from_fn(|axis| if index & (1 << axis) != 0 { half[axis] } else { -half[axis] })).collect()
}

fn load(path: PathBuf) -> Hull {
    Hull::from_file_bytes(&fs::read(path).unwrap()).expect("hull file")
}

#[test]
fn a_model_with_more_points_than_the_limits_is_reduced() {
    let tmp = tempfile::tempdir().unwrap();
    let model = write_model(tmp.path(), "ball", sphere(3000), json!({}));
    let report = hull(tmp.path(), &[&model, "--out", "ball.hull", "--faces", "64"]);
    let ball = load(tmp.path().join("ball.hull"));
    assert!(ball.vertices().len() <= MAX_HULL_VERTICES && ball.face_count() <= MAX_HULL_FACES);
    assert!(ball.vertices().len() > 26, "points were added to the first 26 directions: {report}");
    let shrink = report["shrink"].as_f64().unwrap();
    assert!(shrink > 0.0 && shrink < 0.2, "{report}");
    assert_eq!(report["model_points"], 3000);
    hull(tmp.path(), &[&model, "--out", "again.hull", "--faces", "64"]);
    assert_eq!(fs::read(tmp.path().join("ball.hull")).unwrap(), fs::read(tmp.path().join("again.hull")).unwrap());
}

#[test]
fn a_round_model_keeps_to_the_face_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let model = write_model(tmp.path(), "ball", sphere(3000), json!({}));
    let mut last = f64::INFINITY;
    for (limit, most) in [(Some("8"), 8), (None, 32), (Some("64"), 64)] {
        let file = format!("ball{most}.hull");
        let mut args = vec![model.as_str(), "--out", file.as_str()];
        args.extend(limit.into_iter().flat_map(|limit| ["--faces", limit]));
        let report = hull(tmp.path(), &args);
        let faces = load(tmp.path().join(&file)).face_count();
        assert!(faces <= most && faces * 4 >= most * 3, "{report}");
        let shrink = report["shrink"].as_f64().unwrap();
        assert!(shrink < last, "more faces fit better: {report}");
        last = shrink;
    }
    for wrong in ["7", "65", "many"] {
        let (code, text) = failure(tmp.path(), &["hull", &model, "--out", "no.hull", "--faces", wrong]);
        assert_eq!(code, 2, "{text}");
    }
}

#[test]
fn node_transforms_and_the_scale_apply() {
    let tmp = tempfile::tempdir().unwrap();
    // A quarter turn about z swaps the x and y extents.
    let turned = json!({"translation": [5, 0, 0], "rotation": [0, 0, 0.707_106_77, 0.707_106_77], "scale": [2, 1, 1]});
    let model = write_model(tmp.path(), "block", corners([0.5, 0.25, 1.0]), turned);
    let report = hull(tmp.path(), &[&model, "--out", "block.hull", "--scale", "3"]);
    for (axis, expected) in [1.5, 6.0, 6.0].into_iter().enumerate() {
        assert!((report["size"][axis].as_f64().unwrap() - expected).abs() < 0.001, "{report}");
    }
    let origin = load(tmp.path().join("block.hull")).origin();
    assert!((origin.x - FP::from_int(15)).abs() < FP::from_ratio(1, 1000), "{origin:?}");
}

/// Adds a clip that moves the node, which makes the static importer reject the model.
fn animate(folder: &Path, name: &str) {
    let path = folder.join(format!("{name}.gltf"));
    let mut document: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let keys: Vec<u8> = [0.0f32, 1.0, 0.0, 0.0, 0.0, 9.0, 0.0, 0.0].iter().flat_map(|part| part.to_le_bytes()).collect();
    fs::write(folder.join("keys.bin"), &keys).unwrap();
    let add = |list: &mut Value, item: Value| list.as_array_mut().unwrap().push(item);
    add(&mut document["buffers"], json!({"uri": "keys.bin", "byteLength": keys.len()}));
    add(&mut document["bufferViews"], json!({"buffer": 1, "byteLength": 8}));
    add(&mut document["bufferViews"], json!({"buffer": 1, "byteOffset": 8, "byteLength": 24}));
    add(&mut document["accessors"], json!({"bufferView": 2, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1]}));
    add(&mut document["accessors"], json!({"bufferView": 3, "componentType": 5126, "count": 2, "type": "VEC3"}));
    document["animations"] = json!([{"samplers": [{"input": 2, "output": 3}], "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}]}]);
    fs::write(path, document.to_string()).unwrap();
}

#[test]
fn an_animated_model_gives_its_rest_pose() {
    let tmp = tempfile::tempdir().unwrap();
    let model = write_model(tmp.path(), "walker", corners([0.5, 1.0, 0.25]), json!({"translation": [2, 0, 0]}));
    animate(tmp.path(), "walker");
    let report = hull(tmp.path(), &[&model, "--out", "walker.hull"]);
    assert_eq!(report["size"], json!([1.0, 2.0, 0.5]), "{report}");
    let origin = load(tmp.path().join("walker.hull")).origin();
    assert!((origin.x - FP::from_int(2)).abs() < FP::from_ratio(1, 1000), "{origin:?}");
}

#[test]
fn bad_models_and_command_lines_are_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let flat = write_model(tmp.path(), "flat", corners([1.0, 0.0, 1.0]), json!({}));
    let cube = write_model(tmp.path(), "cube", corners([1.0; 3]), json!({}));
    let empty = write_model(tmp.path(), "empty", corners([1.0; 3]), json!({}));
    let without_mesh = fs::read_to_string(tmp.path().join(&empty)).unwrap().replace("\"mesh\":0", "\"name\":\"none\"");
    fs::write(tmp.path().join(&empty), without_mesh).unwrap();
    fs::write(tmp.path().join("taken.hull"), b"keep").unwrap();
    fs::write(tmp.path().join("part#2.glb"), b"").unwrap();
    fs::write(tmp.path().join("broken.glb"), b"not a model").unwrap();
    let cases: &[(&[&str], i32, &str)] = &[
        (&["hull", "missing.glb", "--out", "a.hull"], 1, "no model file"),
        (&["hull", &empty, "--out", "a.hull"], 1, "no mesh"),
        (&["hull", "part#2.glb", "--out", "a.hull"], 1, "rename"),
        (&["hull", "broken.glb", "--out", "a.hull"], 1, "cannot read"),
        (&["hull", &flat, "--out", "a.hull"], 1, "is flat"),
        (&["hull", &cube, "--out", "a.hull", "--scale", "101"], 1, "out of range"),
        (&["hull", &cube, "--out", "taken.hull"], 1, "already exists"),
        (&["hull", &cube, "--out", "a.hull", "--scale", "-1"], 2, "--scale"),
        (&["hull", &cube], 2, "--out"),
        (&["hull", "--out", "a.hull"], 2, "one model file"),
    ];
    for (args, code, text) in cases {
        let (actual, message) = failure(tmp.path(), args);
        assert_eq!(actual, *code, "{args:?}: {message}");
        assert!(message.contains(text), "{args:?}: {message}");
    }
    assert!(!tmp.path().join("a.hull").exists());
    assert_eq!(fs::read(tmp.path().join("taken.hull")).unwrap(), b"keep");
}

#[test]
fn a_hull_from_a_repository_model_comes_to_rest_on_a_floor() {
    let tmp = tempfile::tempdir().unwrap();
    let model = Path::new(env!("CARGO_MANIFEST_DIR")).join("../orr_app/examples/avatars/blue.glb");
    hull(tmp.path(), &[model.to_str().unwrap(), "--out", "avatar.hull"]);
    let hulls = std::sync::Arc::new(HullSet::new(vec![load(tmp.path().join("avatar.hull"))]));

    let mut builder = ComponentRegistryBuilder::new();
    register(&mut builder);
    let mut frame = Frame::new(builder.build());
    init(&mut frame, PhysicsConfig::default());
    let ground = Shape::cuboid(FP::from_int(20), FP::HALF, FP::from_int(20));
    spawn_body(&mut frame, Body::new_static(FPVec3::new(FP::ZERO, -FP::HALF, FP::ZERO)), Collider::new(ground));
    let start = FPVec3::new(FP::ZERO, FP::from_int(2), FP::ZERO);
    let body = hulls.body(start, 0, FP::ONE).unwrap();
    let dropped = spawn_body(&mut frame, body, Collider::new(hulls.shape(0).unwrap()));

    let mut scratch = Scratch::with_hulls(hulls.clone());
    for _ in 0..600 {
        step(&mut frame, &mut scratch);
    }
    let height = frame.get::<Body>(dropped).unwrap().pos.y;
    assert!(is_asleep(&frame, dropped), "still moving at height {height:?}");
    assert!(height > FP::ZERO && height < FP::from_int(2), "{height:?}");
}
