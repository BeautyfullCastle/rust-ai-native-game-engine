//! The 3D selection outline stays on the selected body while the editor queries the rows again.
#![allow(clippy::disallowed_types)]
#![allow(clippy::float_arithmetic)] // Pointer coordinates are view-only.

mod common;

use std::time::{Duration, Instant};

use common::{target_named, temp_path};
use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use orr_editor::game::EditorGame;
use orr_editor::viewport3d::gizmo::{self, Part, Pose, Shape, View};
use orr_editor::{Editor, EditorApp};
use orr_fp::{FPVec3, FP};

const FIXTURE: &str = include_str!("../../../scenes/yard3d_authoring.scene.yaml");

fn settle(h: &mut Harness<'_, EditorApp>) {
    for _ in 0..2 {
        h.state_mut().editor.sync();
        h.run_steps(2);
    }
    let end = Instant::now() + Duration::from_secs(3);
    while !h.state().editor.yard_rows_coherent() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(1));
        h.step();
    }
    assert!(h.state().editor.yard_rows_coherent(), "Yard3D rows settle");
}

fn open(name: &str, selected: &str) -> Harness<'static, EditorApp> {
    let path = temp_path(name);
    std::fs::write(&path, FIXTURE).unwrap();
    let mut editor = Editor::open_game(&path, EditorGame::Yard3D).expect("real Yard3D editor");
    editor.sync();
    let mut h = Harness::builder()
        .with_size([1500.0, 1000.0])
        .with_step_dt(1.0 / 60.0)
        .build_eframe(move |_| EditorApp::new(editor, None));
    h.state_mut().editor.camera3d = orr_render::OrbitCamera::new([2.0, 1.0, 0.0], 0.6, 0.5, 9.0);
    settle(&mut h);
    assert!(h.state_mut().editor.select_named(selected));
    settle(&mut h);
    h
}

/// The outlined body position of at least `count` frames, up to the frame with current rows.
fn frames(h: &mut Harness<'_, EditorApp>, count: usize) -> Vec<Option<[f32; 3]>> {
    let end = Instant::now() + Duration::from_secs(3);
    let mut outlined = Vec::new();
    while outlined.len() < count || !h.state().editor.yard_rows_coherent() {
        assert!(Instant::now() < end, "Yard3D rows settle");
        std::thread::sleep(Duration::from_millis(1));
        h.step();
        outlined.push(h.state().editor.selected_item().map(|item| item.transform.pos.to_array()));
    }
    outlined
}

/// A screen point on the X arrow of the move handle, and the direction along it.
fn x_arrow(h: &Harness<'_, EditorApp>) -> (Pos2, egui::Vec2) {
    let app = h.state();
    let pose = Pose::read(&app.editor.inspect().unwrap().components).unwrap();
    let tool = app.gizmo_tool();
    let camera = app.editor.camera3d.camera();
    let view = View { camera: &camera, rect: app.ui.viewport_rect.unwrap(), ppp: 1.0 };
    let handles = gizmo::handles(&view, tool, pose.origin(), pose.axes(tool), pose.scales_per_axis());
    let arrow = handles.iter().find(|handle| handle.part == Part::Axis(0)).unwrap();
    let Shape::Arrow(start, end) = &arrow.shape else { panic!("the X handle is an arrow") };
    (*start + (*end - *start) * 0.85, (*end - *start).normalized())
}

fn primary(h: &mut Harness<'_, EditorApp>, pos: Pos2, pressed: bool) {
    h.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::default() });
}

fn move_to(h: &mut Harness<'_, EditorApp>, x: i32) -> bool {
    h.state_mut().editor.set_yard_transform(
        FPVec3::new(FP::from_int(x), FP::from_int(5), FP::from_int(-1)),
        [FP::ZERO, FP::ZERO, FP::ZERO, FP::ONE],
    )
}

#[test]
fn a_gizmo_drag_keeps_the_outline_on_the_dragged_body_on_every_frame() {
    let mut h = open("outline-drag.scene.yaml", "box_right");
    h.key_press(Key::W);
    settle(&mut h);
    let (from, along) = x_arrow(&h);
    h.event(Event::PointerMoved(from));
    h.step();
    primary(&mut h, from, true);
    h.step();
    let mut outlined = Vec::new();
    for step in 1..=30 {
        h.event(Event::PointerMoved(from + along * (step as f32 * 3.0)));
        outlined.extend(frames(&mut h, 1));
    }
    primary(&mut h, from + along * 90.0, false);
    outlined.extend(frames(&mut h, 20));
    assert!(outlined.iter().all(Option::is_some), "a frame lost the outline: {outlined:?}");
    let xs: Vec<f32> = outlined.iter().map(|at| at.unwrap()[0]).collect();
    assert!(xs[29] > xs[0], "the outline follows the drag before the release: {xs:?}");
    assert!(xs.windows(2).all(|pair| pair[1] >= pair[0]), "the outline never jumps back: {xs:?}");
}

#[test]
fn a_typed_edit_its_undo_and_redo_keep_the_outline_on_every_frame() {
    let mut h = open("outline-edit.scene.yaml", "box_right");
    let (start, moved) = ([2.0, 3.0, 0.0], [1.0, 5.0, -1.0]);
    let check = |outlined: Vec<Option<[f32; 3]>>, from: [f32; 3], to: [f32; 3]| {
        assert!(outlined.iter().all(|at| *at == Some(from) || *at == Some(to)), "{outlined:?}");
        assert_eq!(outlined.last(), Some(&Some(to)), "{outlined:?}");
    };
    assert!(move_to(&mut h, 1));
    check(frames(&mut h, 20), start, moved);
    assert!(h.state_mut().editor.undo());
    check(frames(&mut h, 20), moved, start);
    assert!(h.state_mut().editor.redo());
    check(frames(&mut h, 20), start, moved);
}

#[test]
fn a_deletion_never_moves_the_outline_to_another_body() {
    for (deleted, kept) in [("box_left", Some([2.0, 3.0, 0.0])), ("box_right", None)] {
        let mut h = open(&format!("outline-delete-{deleted}.scene.yaml"), "box_right");
        if deleted != "box_right" {
            let target = target_named(&h.state().editor, deleted);
            h.state_mut().editor.host_call("world.despawn", serde_json::json!({"entity": target.param()})).unwrap();
        } else {
            assert!(h.state_mut().editor.delete_selected());
        }
        let outlined = frames(&mut h, 20);
        assert!(outlined.iter().all(|at| at.is_none() || *at == kept), "{deleted}: {outlined:?}");
        assert_eq!(outlined.last(), Some(&kept), "{deleted}");
        if kept.is_none() {
            assert!(outlined.iter().all(Option::is_none), "a deleted body keeps an outline: {outlined:?}");
        }
    }
}

#[test]
fn a_reused_handle_play_and_a_scene_load_never_carry_the_outline_over() {
    let mut h = open("outline-reuse.scene.yaml", "box_right");
    let old = h.state().editor.selected_item().expect("outlined").entity;
    assert!(h.state_mut().editor.delete_selected());
    assert!(h.state_mut().editor.spawn_yard_body(FPVec3::new(FP::from_int(-3), FP::from_int(2), FP::ZERO)));
    let outlined = frames(&mut h, 20);
    let spawned = Some([-3.0, 2.0, 0.0]);
    assert!(outlined.iter().all(|at| at.is_none() || *at == spawned), "{outlined:?}");
    assert_eq!(outlined.last(), Some(&spawned), "{outlined:?}");
    assert_eq!(h.state().editor.selected_item().unwrap().entity.index, old.index, "the slot is reused");

    let path = h.state().editor.path().unwrap();
    assert!(h.state_mut().editor.open_path_discarding(&path));
    let loaded = frames(&mut h, 10);
    assert!(loaded.iter().all(Option::is_none), "{loaded:?}");

    settle(&mut h);
    assert!(h.state_mut().editor.select_named("box_right"));
    settle(&mut h);
    let before = h.state().editor.selected_item().expect("outlined").entity;
    h.state_mut().editor.play();
    for _ in 0..20 {
        h.step();
        let app = h.state();
        let outlined = app.editor.selected_item().map(|item| item.entity);
        assert!(outlined.is_none() || outlined == Some(before), "{outlined:?}");
    }
}
