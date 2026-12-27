//! A GLB with common export settings through the raw static import.
use super::{digest, import_package, Request, SourceFormat};
use crate::model_bindings::ModelKind;
use serde_json::{json, Value};
use std::{fs, path::Path};

#[path = "../../../orr_model/tests/common/export_fixture.rs"]
mod export_fixture;

#[cfg(feature = "room-animated-models")]
pub(crate) const SKINNED: &[u8] = include_bytes!("../../../orr_model/tests/fixtures/blender/skinned-5.3.glb");
#[cfg(feature = "room-animated-models")]
const SKINNED_TEXTURED: &[u8] = include_bytes!("../../../orr_model/tests/fixtures/blender/skinned-textured-4.0.glb");

/// The strict importer refuses it; `edit` changes the document before packing.
pub(crate) fn common_glb(edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    glb_with_color(export_fixture::PNG, "image/png", edit)
}

fn glb_with_color(color: &[u8], mime: &str, edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let (mut document, mut bin) = export_fixture::cube();
    let views = document["bufferViews"].as_array_mut().unwrap();
    let view = views.len();
    views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": color.len()}));
    bin.extend_from_slice(color);
    bin.resize(bin.len().next_multiple_of(4), 0);
    for image in document["images"].as_array_mut().unwrap() {
        image.as_object_mut().unwrap().remove("uri");
        image["bufferView"] = view.into();
        image["mimeType"] = mime.into();
    }
    document["buffers"] = json!([{"byteLength": bin.len()}]);
    edit(&mut document);
    let mut text = export_fixture::bytes(&document);
    text.resize(text.len().next_multiple_of(4), b' ');
    let total = 12 + 8 + text.len() + 8 + bin.len();
    let mut glb = b"glTF".to_vec();
    glb.extend([2, total as u32, text.len() as u32, 0x4E4F_534A].into_iter().flat_map(u32::to_le_bytes));
    glb.extend(text);
    glb.extend([bin.len() as u32, 0x004E_4942].into_iter().flat_map(u32::to_le_bytes));
    glb.extend(bin);
    glb
}

fn request(root: &Path, source: &[u8]) -> Request {
    fs::write(root.join("source.glb"), source).unwrap();
    fs::write(root.join("LICENSE.txt"), b"Example license text\n").unwrap();
    Request {
        source: root.join("source.glb"),
        license: root.join("LICENSE.txt"),
        destination: root.join("package"),
        name: "common-export".into(),
        version: "1.0.0".into(),
        kind: ModelKind::Static,
        source_format: SourceFormat::RawGlb,
        license_acknowledged: true,
    }
}

fn entries(root: &Path) -> usize {
    fs::read_dir(root).unwrap().count()
}

#[test]
fn a_common_export_is_published_as_a_cooked_model_with_notes() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    let source = common_glb(|_| {});
    let refuse = |_: &str| panic!("embedded resources only");
    assert!(orr_model::import::import_with_resolver("model.glb", &source, refuse).is_err());
    let (model, notes) = orr_model::import::common::import_with_resolver("model.glb", &source, refuse).unwrap();

    let report = import_package(request(&root, &source)).unwrap();

    let published = fs::read(report.root.join("model.orrmodel")).unwrap();
    assert_eq!(published, model.to_bytes().unwrap());
    assert_eq!(report.asset, "model.orrmodel");
    assert_eq!(report.source_sha256, digest(&published));
    let mut listed = notes.clone();
    super::listed_notes(&mut listed, orr_render::SCALAR_SHADING);
    assert_eq!(report.notes, listed);
    assert!(!report.notes.is_empty());
    assert!(!report.root.join("model.glb").exists());
    assert_eq!(fs::read(root.join("source.glb")).unwrap(), source);
}

#[test]
fn kept_factors_are_listed_only_when_they_cannot_be_drawn() {
    let source = common_glb(|document| {
        let pbr = &mut document["materials"][0]["pbrMetallicRoughness"];
        pbr["metallicFactor"] = 0.8.into();
        pbr["roughnessFactor"] = 0.3.into();
    });
    let refuse = |_: &str| panic!("embedded resources only");
    let (_, notes) = orr_model::import::common::import_with_resolver("model.glb", &source, refuse).unwrap();
    let texts = |drawn: bool| {
        let mut listed = notes.clone();
        super::listed_notes(&mut listed, drawn);
        listed.iter().map(ToString::to_string).filter(|text| text.contains("roughness 0.3")).collect::<Vec<_>>()
    };
    assert!(texts(true).is_empty());
    assert_eq!(texts(false), ["material 0 \"Material\": metallic 0.8 and roughness 0.3 kept, only scalar shading draws them"]);
}

#[test]
fn a_jpeg_base_color_is_published_as_decoded_pixels() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    let jpeg = include_bytes!("../../../orr_model/tests/fixtures/jpeg/progressive.jpg");
    let source = glb_with_color(jpeg, "image/jpeg", |_| {});

    let report = import_package(request(&root, &source)).unwrap();

    let published = fs::read(report.root.join("model.orrmodel")).unwrap();
    let model = orr_model::StaticModel::from_bytes(&published).unwrap();
    let image = &model.source().images[0];
    assert_eq!((image.width, image.height), (24, 16));
    let red = &image.rgba8[(4 * 24 + 6) * 4..][..4];
    assert!(red[0] > 200 && red[1] < 50 && red[2] < 50 && red[3] == 255, "{red:?}");
}

/// Files Blender exported, with a light and with a textured material.
#[test]
fn blender_files_are_published_and_load_again() {
    for source in [
        include_bytes!("../../../orr_model/tests/fixtures/blender/lights-5.3.glb").as_slice(),
        include_bytes!("../../../orr_model/tests/fixtures/blender/textured-4.0.glb").as_slice(),
    ] {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        let report = import_package(request(&root, source)).unwrap();
        let published = fs::read(report.root.join("model.orrmodel")).unwrap();
        let model = orr_model::StaticModel::from_bytes(&published).unwrap();
        assert_eq!(model.source().primitives[0].vertices.len(), 24);
        assert!(!report.notes.is_empty());
    }
}

/// Skinned files that Blender exported: cooked with notes, installed, loaded and posed.
#[cfg(feature = "room-animated-models")]
#[test]
fn blender_skinned_files_are_published_installed_and_posed() {
    for (source, clips) in [(SKINNED, 1), (SKINNED_TEXTURED, 2)] {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        let mut request = request(&root, source);
        request.kind = ModelKind::Animated;

        let report = import_package(request).unwrap();

        assert_eq!((report.asset.as_str(), report.kind), ("model.animated.json", ModelKind::Animated));
        assert!(!report.root.join("model.glb").exists());
        let texts: Vec<_> = report.notes.iter().map(ToString::to_string).collect();
        assert!(texts.iter().any(|text| text.contains("double-sided")), "{texts:#?}");
        let runtime = orr_sample::room_project::compiled_runtime();
        let project_root = root.join("project");
        fs::create_dir(&project_root).unwrap();
        orr_package::Project::open_for_install(&project_root, runtime.engine_version.clone()).unwrap();
        let project = orr_package::Project::open(&project_root, runtime).unwrap();
        project.install(std::slice::from_ref(&report.root)).unwrap();
        let loaded =
            crate::model_bindings::load_asset_from_project(&project, "common-export", &report.asset, ModelKind::Animated)
                .unwrap();
        assert_eq!(loaded.source_hash(), report.source_sha256);
        let model = loaded.animated_model().unwrap();
        assert_eq!(model.source().clips.len(), clips);
        model.bounds(&model.sample_clip(0, 0.5).unwrap()).unwrap();
    }
}

#[cfg(feature = "room-animated-models")]
#[test]
fn a_common_file_without_clips_is_not_an_animated_model() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    let mut request = request(&root, include_bytes!("../../../orr_model/tests/fixtures/blender/startup-5.3.glb"));
    request.kind = ModelKind::Animated;
    let before = entries(&root);

    let error = import_package(request).err().expect("no clip");

    assert!(error.contains("at least one animation clip"), "{error}");
    assert_eq!(entries(&root), before);
}

#[test]
fn a_refused_file_leaves_nothing_behind() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    let source = common_glb(|document| document["materials"][0]["alphaMode"] = "MASK".into());
    let request = request(&root, &source);
    let before = entries(&root);

    let error = import_package(request).err().expect("alpha mask is refused");

    assert!(error.starts_with("static GLB import:") && error.contains("MASK"), "{error}");
    assert_eq!(entries(&root), before);
}

#[test]
fn a_common_export_never_replaces_an_existing_destination() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    let request = request(&root, &common_glb(|_| {}));
    fs::create_dir(&request.destination).unwrap();
    fs::write(request.destination.join("model.orrmodel"), b"keep").unwrap();
    let before = entries(&root);

    assert!(import_package(request).is_err());

    assert_eq!(fs::read(root.join("package/model.orrmodel")).unwrap(), b"keep");
    assert_eq!(entries(&root.join("package")), 1);
    assert_eq!(entries(&root), before);
}
