//! Files that Blender itself exported (`fixtures/blender/generate.py`), oldest and newest version tried.
#![cfg(all(feature = "import", feature = "import-jpeg"))]
#![allow(clippy::float_arithmetic)]
use orr_model::import::{self, common, geometry, ImportNote, Item, MaterialMap, Owner};
use orr_model::{Error, ScalarFactors, StaticModel};

macro_rules! exports {
    ($name:literal) => {
        [
            include_bytes!(concat!("fixtures/blender/", $name, "-4.0.glb")).as_slice(),
            include_bytes!(concat!("fixtures/blender/", $name, "-5.3.glb")).as_slice(),
        ]
    };
}

fn no_files(uri: &str) -> Result<Vec<u8>, Error> {
    panic!("a .glb holds everything, asked for {uri}")
}

fn read(file: &[u8]) -> Result<(StaticModel, Vec<ImportNote>), Error> {
    common::import_with_resolver("model.glb", file, no_files)
}

/// Blender's default cube: 24 corners of a cube from -1 to 1.
fn assert_cube(file: &[u8], model: &StaticModel) {
    let [primitive] = model.source().primitives.as_slice() else { panic!("one primitive expected") };
    assert_eq!((primitive.vertices.len(), primitive.indices.len()), (24, 36));
    assert!(primitive.vertices.iter().all(|v| v.position.iter().all(|x| (x.abs() - 1.0).abs() < 1.0e-6)));
    let shape = geometry::read_with_resolver("model.glb", file, no_files).unwrap();
    assert_eq!(shape.primitives.len(), 1);
    assert!(primitive.vertices.iter().map(|v| v.position).eq(shape.primitives[0].positions.iter().copied()));
}

#[test]
fn the_startup_scene_is_read() {
    for file in exports!("startup") {
        assert!(import::import_with_resolver("model.glb", file, no_files).is_err(), "the strict import stays strict");
        let (model, notes) = read(file).unwrap();
        assert_cube(file, &model);
        assert_eq!(model.source().materials[0].scalar, Some(ScalarFactors { metallic: 0.0, roughness: 0.5 }));
        let material = Item { index: 0, name: Some("Material".into()) };
        assert!(notes.contains(&ImportNote::DoubleSided { material }), "{notes:#?}");
        assert_eq!(notes.len(), 2, "{notes:#?}");
    }
}

/// Blender lists the lights extension as required, so refusing it would refuse the whole scene.
#[test]
fn exported_lights_and_cameras_are_ignored_with_a_note() {
    for file in exports!("lights") {
        let (model, notes) = read(file).unwrap();
        assert_cube(file, &model);
        let light = |note: &ImportNote| matches!(note, ImportNote::ExtensionIgnored { extension, owner: Owner::Part { array: "nodes", .. } } if extension == "KHR_lights_punctual");
        assert!(notes.iter().any(light), "{notes:#?}");
        assert!(notes.iter().any(|note| matches!(note, ImportNote::CameraIgnored { .. })), "{notes:#?}");
    }
}

#[test]
fn base_color_textures_are_read_and_other_maps_are_noted() {
    for file in exports!("textured") {
        let (model, notes) = read(file).unwrap();
        assert_cube(file, &model);
        let [image] = model.source().images.as_slice() else { panic!("only the base color image is read") };
        assert_eq!((image.width, image.height), (8, 8));
        // The gradient has red to the right and green up; glTF stores the top row first.
        assert_eq!(image.rgba8[..4], [0, 255, 64, 255]);
        assert_eq!(image.rgba8[28..32], [255, 255, 64, 255]);
        for map in [MaterialMap::Normal, MaterialMap::MetallicRoughness] {
            assert!(notes.iter().any(|note| matches!(note, ImportNote::MaterialMapIgnored { map: found, .. } if *found == map)), "{notes:#?}");
        }
        assert!(notes.iter().any(|note| matches!(note, ImportNote::AnimationIgnored { .. })), "{notes:#?}");
        assert!(notes.iter().any(|note| matches!(note, ImportNote::AttributeIgnored { attribute, .. } if attribute == "TEXCOORD_1")), "{notes:#?}");
    }
    for file in exports!("jpeg") {
        let (model, _) = read(file).unwrap();
        assert_cube(file, &model);
        let image = &model.source().images[0];
        assert_eq!((image.width, image.height), (8, 8));
        assert!(image.rgba8[1] > 200 && image.rgba8[0] < 60, "{:?}", &image.rgba8[..4]);
    }
}

#[test]
fn a_texture_without_a_uv_map_is_refused_by_name() {
    for file in exports!("no-uv") {
        let message = read(file).unwrap_err().to_string();
        assert!(message.contains("\"Paint\"") && message.contains("no UV map"), "{message}");
        assert!(geometry::read_with_resolver("model.glb", file, no_files).is_ok());
    }
}
