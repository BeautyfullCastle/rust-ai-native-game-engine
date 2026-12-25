use super::*;
use orr_fp::{FPQuat, FPVec3, FP};

fn view(camera: &Camera3D) -> View<'_> {
    View { camera, rect: Rect::from_min_size(Pos2::new(100.0, 50.0), egui::vec2(800.0, 600.0)), ppp: 1.5 }
}

/// A camera on +z looking at the origin.
fn front() -> Camera3D {
    Camera3D::perspective([0.0, 0.0, 10.0], [0.0; 3], 60.0)
}

const WORLD: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn pose() -> Pose {
    Pose { body: true, pos: FPVec3::new(FP::ONE, FP::from_int(2), FP::from_int(3)), rot: Orientation::Quat(FPQuat::IDENTITY), size: Some(Size::Box(FPVec3::new(FP::ONE, FP::ONE, FP::ONE))) }
}

#[test]
fn handle_length_is_constant_on_screen() {
    for distance in [3.0, 30.0, 200.0] {
        let camera = Camera3D::perspective([0.0, 0.0, distance], [0.0; 3], 60.0);
        let view = view(&camera);
        let length = view.world_length([0.0; 3], LENGTH).unwrap();
        let on_screen = view.project([length, 0.0, 0.0]).unwrap().x - view.project([0.0; 3]).unwrap().x;
        assert!((on_screen - LENGTH).abs() < 0.1, "{on_screen}");
    }
}

#[test]
fn ray_maths_and_its_degenerate_cases() {
    let down = ([2.0, 0.0, 5.0], [0.0, 0.0, -1.0]);
    assert_eq!(ray_axis([0.0; 3], WORLD[0], down), Some(2.0));
    assert_eq!(ray_axis([0.0; 3], WORLD[2], down), None, "a ray along the axis gives no parameter");
    assert_eq!(ray_plane([0.0; 3], WORLD[2], down), Some([2.0, 0.0, 0.0]));
    assert_eq!(ray_plane([0.0; 3], WORLD[0], down), None, "a ray in the plane gives no point");
    let a = ring_angle([0.0; 3], WORLD[2], [1.0, 0.0, 0.0]).unwrap();
    let b = ring_angle([0.0; 3], WORLD[2], [0.0, 1.0, 0.0]).unwrap();
    assert!((b - a - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    assert_eq!(ring_angle([0.0; 3], WORLD[2], [0.0; 3]), None);
    assert_eq!(snapped(1.3, Some(0.5)), 1.5);
    assert_eq!(snapped(1.3, None), 1.3);
}

#[test]
fn an_axis_that_points_at_the_camera_has_no_handle_and_the_others_are_hit() {
    let camera = front();
    let view = view(&camera);
    let move_handles = handles(&view, Tool::Move, [0.0; 3], WORLD, true);
    assert!(move_handles.iter().all(|h| h.part != Part::Axis(2)));
    let center = view.project([0.0; 3]).unwrap();
    assert_eq!(hit(&move_handles, center + egui::vec2(60.0, 0.0)), Some(Part::Axis(0)));
    assert_eq!(hit(&move_handles, center + egui::vec2(0.0, -60.0)), Some(Part::Axis(1)));
    assert_eq!(hit(&move_handles, center + egui::vec2(32.0, -32.0)), Some(Part::Plane(2)));
    assert_eq!(hit(&move_handles, center), None, "the entity itself stays pickable");
    assert_eq!(hit(&move_handles, center + egui::vec2(-60.0, 60.0)), None);
    let scale = handles(&view, Tool::Scale, [0.0; 3], WORLD, true);
    assert_eq!(hit(&scale, center), Some(Part::ScaleAll));
    assert_eq!(handles(&view, Tool::Scale, [0.0; 3], WORLD, false).len(), 1);
    assert!(handles(&view, Tool::Move, [0.0, 0.0, 20.0], WORLD, true).is_empty(), "behind the camera");
}

#[test]
fn rings_turn_face_on_and_edge_on_without_jumps() {
    let camera = front();
    let view = view(&camera);
    let center = view.project([0.0; 3]).unwrap();
    // Face-on ring of Z: a quarter turn counterclockwise on screen, then on past half a turn.
    let mut drag = Drag::start(&view, Part::Ring(2), [0.0; 3], WORLD, center + egui::vec2(80.0, 0.0)).unwrap();
    let Delta::Turn { radians, .. } = drag.delta(&view, center + egui::vec2(0.0, -80.0), false) else { panic!() };
    assert!((radians - std::f64::consts::FRAC_PI_2).abs() < 1e-3, "{radians}");
    drag.delta(&view, center + egui::vec2(-80.0, 0.0), false);
    let Delta::Turn { radians, .. } = drag.delta(&view, center + egui::vec2(0.0, 80.0), false) else { panic!() };
    assert!((radians - 1.5 * std::f64::consts::PI).abs() < 1e-3, "{radians}");
    // Edge-on ring of Y: dragging right turns the near side right, which is positive about +Y.
    let mut drag = Drag::start(&view, Part::Ring(1), [0.0; 3], WORLD, center).unwrap();
    let Delta::Turn { radians, .. } = drag.delta(&view, center + egui::vec2(40.0, 0.0), false) else { panic!() };
    assert!((radians - 0.5).abs() < 1e-3, "{radians}");
    let Delta::Turn { radians, .. } = drag.delta(&view, center + egui::vec2(40.0, 0.0), true) else { panic!() };
    assert!((radians - 30.0_f64.to_radians()).abs() < 1e-9, "{radians}");
}

#[test]
fn a_move_changes_only_its_axis_and_snaps() {
    let camera = front();
    let view = view(&camera);
    let start = pose();
    let center = view.project(start.origin()).unwrap();
    let mut drag = Drag::start(&view, Part::Axis(0), start.origin(), WORLD, center + egui::vec2(60.0, 0.0)).unwrap();
    let moved = start.apply(drag.delta(&view, center + egui::vec2(130.0, 25.0), true));
    assert!(moved.pos.x > start.pos.x);
    assert_eq!((moved.pos.x - start.pos.x).to_f64() % MOVE_SNAP, 0.0);
    assert_eq!((moved.pos.y, moved.pos.z), (start.pos.y, start.pos.z));
    assert_eq!(moved.writes(&start).len(), 1);
    assert_eq!(start.apply(drag.delta(&view, center + egui::vec2(60.0, 0.0), false)), start);
}

#[test]
fn turns_keep_a_unit_quaternion_and_wrap_degrees() {
    let start = pose();
    let turned = start.apply(Delta::Turn { axis: 1, radians: -7.0 });
    let Orientation::Quat(q) = turned.rot else { panic!() };
    assert!((q.length_sq() - FP::ONE).abs() < orr_fp::fp!(0.001));
    let placed = Pose { body: false, rot: Orientation::Degrees(FPVec3::new(FP::ZERO, FP::from_int(350), FP::ZERO)), ..start };
    let turned = placed.apply(Delta::Turn { axis: 1, radians: 15.0_f64.to_radians() });
    assert_eq!(turned.rot, Orientation::Degrees(FPVec3::new(FP::ZERO, FP::from_int(5), FP::ZERO)));
}

#[test]
fn scale_is_clamped_and_round_shapes_scale_uniformly() {
    let start = pose();
    let tiny = start.apply(Delta::Scale([0.0001, 1.0, 1.0]));
    assert_eq!(tiny.size, Some(Size::Box(FPVec3::new(orr_fp::fp!(0.05), FP::ONE, FP::ONE))));
    let capsule = Pose { size: Some(Size::Capsule { half_length: FP::ONE, radius: FP::ONE }), ..start };
    assert!(!capsule.scales_per_axis());
    assert_eq!(capsule.apply(Delta::Scale([2.0; 3])).size, Some(Size::Capsule { half_length: FP::from_int(2), radius: FP::from_int(2) }));
    assert!(!Pose { size: None, ..start }.supports(Tool::Scale));
}
