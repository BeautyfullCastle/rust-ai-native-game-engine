//! Real import widgets to a bound object, with the notes on screen.
#![allow(clippy::disallowed_types)]
use super::Panel;
use crate::{editor::Editor, game::EditorGame, model_package_import::common_export_tests::common_glb, model_panel::ModelPanel};
use egui::accesskit::Role;
use egui_kittest::{kittest::Queryable, Harness};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

type State = (Panel, PathBuf);

fn click(h: &mut Harness<'_, State>, label: &str) {
    h.get_by_label(label).scroll_to_me();
    h.run_steps(2);
    h.get_by_label(label).click_accesskit();
    h.run_steps(3);
}

fn text(h: &mut Harness<'_, State>, label: &str, value: &str) {
    h.get_by_role_and_label(Role::TextInput, label).focus();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, label).type_text(value);
    h.run_steps(3);
}

fn import_through_widgets(root: &Path, source: &[u8], kind: &str) -> (Harness<'static, State>, PathBuf) {
    fs::write(root.join("cube.glb"), source).unwrap();
    fs::write(root.join("cube-license.txt"), b"Example license text\n").unwrap();
    let destination = root.join("cube package");
    let mut h = Harness::builder().with_size([900.0, 1600.0]).build_ui_state(
        |ui, state: &mut State| {
            state.0.poll(Some(&state.1), 4, 7);
            state.0.show(ui, true, Some(&state.1), 4, 7);
        },
        (Panel::default(), root.to_path_buf()),
    );
    h.run_steps(3);
    click(&mut h, "Import a model package");
    click(&mut h, kind);
    for (label, value) in [
        ("Raw GLB file", root.join("cube.glb")),
        ("License file", root.join("cube-license.txt")),
        ("Package destination directory", destination.clone()),
        ("Package name", "cube".into()),
        ("Package version", "1.0.0".into()),
    ] {
        text(&mut h, label, value.to_str().unwrap());
    }
    click(&mut h, "I have reviewed rights to distribute this content");
    click(&mut h, "Import raw GLB package");
    let deadline = Instant::now() + Duration::from_secs(10);
    while h.state().0.busy() {
        assert!(Instant::now() < deadline, "{}", h.state().0.status());
        std::thread::sleep(Duration::from_millis(5));
        h.run_steps(3);
    }
    h.run_steps(3);
    assert!(h.query_by_label_contains("Ignored or approximated in").is_some(), "{}", h.state().0.status());
    assert!(h.query_by_label_contains("read as").is_none());
    (h, destination)
}

fn assert_kept_factors(h: &Harness<'_, State>) {
    // The kept factors are a note only when this build cannot draw them.
    let kept = h.query_by_label_contains("roughness 0.5 kept, only scalar shading draws them");
    assert_eq!(kept.is_none(), orr_render::SCALAR_SHADING);
}

#[test]
fn a_common_export_imported_by_widgets_can_be_assigned_to_an_object() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    let (h, package) = import_through_widgets(&root, &common_glb(|_| {}), "Static model");
    assert_kept_factors(&h);
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    orr_package::Project::open_for_install(&project, orr_package::Runtime::content_only().engine_version)
        .unwrap()
        .install(&[package])
        .unwrap();
    let scene = project.join("yard.scene.yaml");
    fs::write(&scene, include_str!("../../../../scenes/yard3d_authoring.scene.yaml")).unwrap();
    let mut editor = Editor::open_game(&scene, EditorGame::Yard3D).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    editor.sync();
    while !editor.yard_rows_coherent() {
        assert!(Instant::now() < deadline, "rows did not settle");
        std::thread::sleep(Duration::from_millis(1));
        editor.sync();
    }
    assert!(editor.select_named("box_right"));
    let checksum = editor.checksum();
    let mut models = ModelPanel::default();
    models.open_for_editor(&editor, true).unwrap();
    models.package = "cube".into();
    models.asset = "model.orrmodel".into();

    models.assign(&editor).unwrap();

    assert_eq!(models.placements(&editor).len(), 1);
    editor.sync();
    assert_eq!(editor.checksum(), checksum);
}

#[cfg(feature = "room-animated-models")]
#[test]
fn a_blender_skinned_model_imported_by_widgets_lists_its_notes() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    let source = crate::model_package_import::common_export_tests::SKINNED;
    let (h, package) = import_through_widgets(&root, source, "Animated model");
    assert_kept_factors(&h);
    assert!(h.query_by_label_contains("double-sided, back faces are not drawn").is_some());
    assert!(h.state().0.status().contains("model.animated.json"), "{}", h.state().0.status());
    assert!(package.join("model.animated.json").is_file());
}
