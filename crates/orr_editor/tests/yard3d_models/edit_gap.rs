//! Bound models stay in the viewport while the editor queries the rows again after an edit.
use super::*;
use egui::{Event, PointerButton, Pos2};
use orr_editor::viewport3d::gizmo::{self, Part, Pose, Shape, View};

fn bound_box_right(scene: &Path) -> Harness<'static, EditorApp> {
    let mut h = headless(scene);
    assert!(h.state_mut().editor.select_named("box_right"));
    settle(&mut h);
    assign_direct(h.state_mut());
    h.state_mut().editor.camera3d = orr_render::OrbitCamera::new([2.0, 1.0, 0.0], 0.6, 0.5, 9.0);
    settle(&mut h);
    h
}

/// The model positions of each of the next frames.
fn frames(h: &mut Harness<'_, EditorApp>, count: usize) -> Vec<Vec<[f32; 3]>> {
    (0..count)
        .map(|_| {
            h.step();
            let app = h.state();
            app.models.placements(&app.editor).iter().map(|placement| placement.instance.translation).collect()
        })
        .collect()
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
    h.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() });
}

#[test]
fn a_gizmo_drag_keeps_the_bound_model_drawn_and_moving_on_every_frame() {
    let temp = tempfile::tempdir().unwrap();
    let mut h = bound_box_right(&install_and_scene(temp.path()));
    h.key_press(egui::Key::W);
    settle(&mut h);
    let (from, along) = x_arrow(&h);
    h.event(Event::PointerMoved(from));
    h.step();
    primary(&mut h, from, true);
    h.step();
    let mut drawn = Vec::new();
    for step in 1..=30 {
        h.event(Event::PointerMoved(from + along * (step as f32 * 3.0)));
        drawn.extend(frames(&mut h, 1));
    }
    primary(&mut h, from + along * 90.0, false);
    drawn.extend(frames(&mut h, 20));
    assert!(drawn.iter().all(|models| models.len() == 1), "a frame lost the model: {drawn:?}");
    let xs: Vec<f32> = drawn.iter().map(|models| models[0][0]).collect();
    assert!(xs[29] > xs[0], "the model follows the drag before the release: {xs:?}");
    assert!(xs.windows(2).all(|pair| pair[1] >= pair[0]), "the model never jumps back: {xs:?}");
}

#[test]
fn a_typed_edit_and_its_undo_keep_the_bound_model_drawn_on_every_frame() {
    let temp = tempfile::tempdir().unwrap();
    let mut h = bound_box_right(&install_and_scene(temp.path()));
    assert!(h.state_mut().editor.set_yard_transform(
        FPVec3::new(FP::from_int(1), FP::from_int(5), FP::from_int(-1)),
        [FP::ZERO, FP::ZERO, FP::ZERO, FP::ONE]
    ));
    let edited = frames(&mut h, 20);
    assert!(edited.iter().all(|models| models.len() == 1), "{edited:?}");
    assert_eq!(edited[19], [[1.0, 5.0, -1.0]]);
    assert!(h.state_mut().editor.undo());
    let undone = frames(&mut h, 20);
    assert!(undone.iter().all(|models| models.len() == 1), "{undone:?}");
    assert_eq!(undone[19], [[2.0, 3.0, 0.0]]);
}

#[test]
fn a_deletion_never_moves_the_bound_model_to_another_entity() {
    for (deleted, left) in [("box_left", 1), ("box_right", 0)] {
        let temp = tempfile::tempdir().unwrap();
        let mut h = bound_box_right(&install_and_scene(temp.path()));
        assert!(h.state_mut().editor.select_named(deleted));
        settle(&mut h);
        assert!(h.state_mut().editor.delete_selected());
        let drawn = frames(&mut h, 20);
        assert!(
            drawn.iter().flatten().all(|at| *at == [2.0, 3.0, 0.0]),
            "{deleted}: {drawn:?}"
        );
        assert_eq!(drawn[19].len(), left, "{deleted}");
        if deleted == "box_right" {
            assert!(drawn.iter().all(Vec::is_empty), "a deleted model lingers: {drawn:?}");
        }
    }
}
