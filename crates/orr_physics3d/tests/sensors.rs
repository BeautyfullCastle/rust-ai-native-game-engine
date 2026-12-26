//! Sensors: they report overlaps, never collide, and roll back.
mod common;

use common::hulls::{sample_hulls, spawn_hull, ROCK};
use common::*;
use orr_ecs::{ComponentRegistryBuilder, Entity, Frame};
use orr_fp::{fp, FPQuat, FPVec3, FP};
use orr_physics3d::{
    init, is_asleep, overlaps, raycast, register, register_sensors, spawn_body, sphere_cast, step, step_with_static_contacts, Body,
    Collider, OverlapPair, PhysicsConfig, QueryFilter, Scratch, Shape, StaticContactError, StaticContactObject, COLLIDER_SENSOR,
    SLEEP_FLAG, TRIGGER_ENTER, TRIGGER_EXIT,
};

fn sensor_frame_with(config: PhysicsConfig) -> Frame {
    let mut builder = ComponentRegistryBuilder::new();
    register(&mut builder);
    register_sensors(&mut builder);
    let mut f = Frame::new(builder.build());
    init(&mut f, config);
    f
}

fn sensor_frame() -> Frame {
    sensor_frame_with(PhysicsConfig::default())
}

fn cube(half: FP) -> Shape {
    Shape::cuboid(half, half, half)
}

/// A static cube zone that sees everything but layer 1, the ground's layer.
fn zone(f: &mut Frame, pos: FPVec3, half: FP) -> Entity {
    spawn_body(f, Body::new_static(pos), Collider::new(cube(half)).with_filter(1, !1).sensor())
}

/// Puts a body on layer 2, where [`zone`] sees it.
fn seen(f: &mut Frame, e: Entity) -> Entity {
    f.get_mut::<Collider>(e).unwrap().layer = 2;
    e
}

fn events(sc: &Scratch) -> Vec<(Entity, Entity, u32)> {
    sc.triggers().iter().map(|event| (event.a, event.b, event.kind)).collect()
}

#[test]
fn a_falling_ball_enters_and_leaves_a_zone_as_if_it_were_not_there() {
    let (mut f, mut plain) = (sensor_frame(), sensor_frame());
    let gate = zone(&mut f, v3!(0, 5, 0), FP::ONE);
    let away = zone(&mut plain, v3!(50, 5, 0), FP::ONE);
    let mut balls = Vec::new();
    for f in [&mut f, &mut plain] {
        ground(f);
        let ball = spawn_sphere(f, v3!(0.2, 9, 0.1), fp!(0.4));
        balls.push(seen(f, ball));
    }
    assert_eq!(gate, away);
    let ball = balls[0];
    let (mut sc, mut plain_sc) = (Scratch::new(), Scratch::new());
    let mut log = Vec::new();
    for _ in 0..200 {
        let start = body(&f, ball).pos;
        step(&mut f, &mut sc);
        step(&mut plain, &mut plain_sc);
        assert_eq!(body(&f, ball), body(&plain, ball), "a sensor changed the motion");
        // The step tests the pose it starts with.
        let inside = (start.y - fp!(5)).abs() <= fp!(1.4);
        assert_eq!(overlaps(&f) == [OverlapPair { a: gate, b: ball }], inside, "ball at {start:?}");
        log.extend(events(&sc));
    }
    assert_eq!(log, [(gate, ball, TRIGGER_ENTER), (gate, ball, TRIGGER_EXIT)]);
    assert!(body(&f, ball).pos.y > fp!(0.3), "the ball still lands on the ground");
}

#[test]
fn every_shape_is_sensed_both_as_the_zone_and_as_the_visitor() {
    let hulls = sample_hulls();
    let shapes = [Shape::sphere(FP::HALF), Shape::capsule(FP::HALF, fp!(0.3)), cube(FP::HALF), hulls.shape(ROCK).unwrap()];
    for zone_shape in shapes {
        for visitor in shapes {
            let mut f = sensor_frame();
            let a = spawn_body(&mut f, Body::new_static(FPVec3::ZERO), Collider::new(zone_shape).sensor());
            let b = spawn_body(&mut f, Body::new_kinematic(v3!(-3, 0, 0)).with_velocity(v3!(6, 0, 0)), Collider::new(visitor));
            let mut sc = Scratch::with_hulls(hulls.clone());
            let mut log = Vec::new();
            for _ in 0..90 {
                step(&mut f, &mut sc);
                log.extend(events(&sc));
            }
            assert_eq!(log, [(a, b, TRIGGER_ENTER), (a, b, TRIGGER_EXIT)], "{zone_shape:?} {visitor:?}");
        }
    }
}

#[test]
fn a_scene_at_rest_notices_what_game_code_places_moves_and_removes() {
    let mut f = sensor_frame();
    let mut sc = Scratch::new();
    let gate = zone(&mut f, FPVec3::ZERO, FP::ONE);
    let place = |f: &mut Frame| spawn_body(f, Body::new_static(FPVec3::ZERO), Collider::new(cube(fp!(0.2))).with_filter(2, !0));
    step(&mut f, &mut sc);
    assert!(events(&sc).is_empty());

    let prop = place(&mut f);
    step(&mut f, &mut sc);
    assert_eq!(events(&sc), [(gate, prop, TRIGGER_ENTER)]);
    step(&mut f, &mut sc);
    assert!(events(&sc).is_empty() && overlaps(&f).len() == 1);

    f.get_mut::<Body>(prop).unwrap().pos = v3!(9, 0, 0);
    step(&mut f, &mut sc);
    assert_eq!(events(&sc), [(gate, prop, TRIGGER_EXIT)]);
    f.get_mut::<Body>(prop).unwrap().pos = FPVec3::ZERO;
    step(&mut f, &mut sc);
    assert_eq!(events(&sc), [(gate, prop, TRIGGER_ENTER)]);

    // The new prop takes over the entity index of the old one.
    f.despawn(prop);
    let next = place(&mut f);
    assert_eq!(next.index, prop.index);
    step(&mut f, &mut sc);
    assert_eq!(events(&sc), [(gate, prop, TRIGGER_EXIT), (gate, next, TRIGGER_ENTER)]);

    // The last sensor of the scene goes away.
    f.despawn(gate);
    step(&mut f, &mut sc);
    assert_eq!(events(&sc), [(gate, next, TRIGGER_EXIT)]);
    assert!(overlaps(&f).is_empty());
}

#[test]
fn sleeping_bodies_stay_asleep_and_stay_sensed() {
    let mut f = sensor_frame();
    let mut sc = Scratch::new();
    ground(&mut f);
    let crate_ = spawn_box(&mut f, v3!(0, 0.5, 0), v3!(0.5, 0.5, 0.5));
    seen(&mut f, crate_);
    let gate = spawn_body(
        &mut f,
        Body::new_kinematic(v3!(-4, 0.5, 0)).with_velocity(v3!(1, 0, 0)),
        Collider::new(cube(FP::HALF)).with_filter(1, !1).sensor(),
    );
    let mut log = Vec::new();
    for _ in 0..150 {
        step(&mut f, &mut sc);
        log.extend(events(&sc));
    }
    assert!(is_asleep(&f, crate_) && log.is_empty());
    let rest = body(&f, crate_);
    for _ in 0..400 {
        step(&mut f, &mut sc);
        assert_eq!(body(&f, crate_), rest, "a moving sensor woke the crate");
        log.extend(events(&sc));
    }
    assert_eq!(log, [(crate_, gate, TRIGGER_ENTER), (crate_, gate, TRIGGER_EXIT)]);
}

#[test]
fn layers_and_masks_filter_sensors_and_queries_skip_them() {
    let mut f = sensor_frame();
    let gate = zone(&mut f, FPVec3::ZERO, FP::ONE);
    let unseen = spawn_body(&mut f, Body::new_static(FPVec3::ZERO), Collider::new(cube(fp!(0.1))));
    step(&mut f, &mut Scratch::new());
    assert!(overlaps(&f).is_empty(), "layer 1 is outside the mask of the zone");

    let (from, reach) = (v3!(-5, 0.5, 0), fp!(20));
    let all = QueryFilter { include_sensors: true, ..QueryFilter::default() };
    assert_eq!(raycast(&mut f, from, FPVec3::X, reach, QueryFilter::default()), None);
    assert_eq!(raycast(&mut f, from, FPVec3::X, reach, all).unwrap().entity, gate);
    let ball = FP::HALF;
    assert_eq!(sphere_cast(&mut f, from, FPVec3::X, reach, ball, QueryFilter::default()).unwrap().entity, unseen);
    assert_eq!(sphere_cast(&mut f, from, FPVec3::X, reach, ball, all).unwrap().entity, gate);
}

#[test]
fn without_registration_a_sensor_only_lets_through() {
    let mut f = new_frame();
    ground(&mut f);
    spawn_body(&mut f, Body::new_static(v3!(0, 3, 0)), Collider::new(cube(FP::ONE)).sensor());
    let ball = spawn_sphere(&mut f, v3!(0, 6, 0), fp!(0.4));
    let mut sc = Scratch::new();
    for _ in 0..240 {
        step(&mut f, &mut sc);
        assert!(sc.triggers().is_empty() && overlaps(&f).is_empty());
    }
    let height = body(&f, ball).pos.y;
    assert!(height > fp!(0.3) && height < FP::HALF, "ball at {height}");
}

#[test]
fn external_geometry_does_not_hold_a_sensor_and_errors_report_no_events() {
    let mut f = sensor_frame();
    let terrain = StaticContactObject { entity: f.spawn(), friction: FP::ZERO, restitution: FP::ZERO, layer: 1, mask: !0 };
    let probe = spawn_sphere(&mut f, v3!(0, 1, 0), FP::HALF);
    let sensor = f.get_mut::<Collider>(probe).unwrap();
    *sensor = sensor.sensor();
    let ball = spawn_sphere(&mut f, v3!(0.2, 1, 0), FP::HALF);
    let before = f.to_bytes();
    let mut sc = Scratch::new();
    let failed = step_with_static_contacts(&mut f, &mut sc, &[terrain], &mut |_, _, _| Err("no"));
    assert_eq!(failed, Err(StaticContactError::Provider("no")));
    assert!(sc.triggers().is_empty() && f.to_bytes() == before);
    step_with_static_contacts(&mut f, &mut sc, &[terrain], &mut |bodies, _, _| {
        assert_eq!(bodies.iter().map(|current| current.entity).collect::<Vec<_>>(), [ball]);
        Ok::<_, ()>(())
    })
    .unwrap();
    assert_eq!(events(&sc), [(probe, ball, TRIGGER_ENTER)]);
}

/// Mixed bodies fall through three zones onto the ground.
fn shower() -> (Frame, Scratch) {
    let hulls = sample_hulls();
    let mut f = sensor_frame();
    ground(&mut f);
    for (x, half) in [(-1, fp!(0.8)), (0, fp!(1.5)), (1, fp!(0.6))] {
        zone(&mut f, FPVec3::new(FP::from_int(x), fp!(2), FP::ZERO), half);
    }
    let turn = FPQuat::from_axis_angle(v3!(1, 2, 0.5).normalize_or_zero(), fp!(0.7));
    for i in 0..24 {
        let pos = FPVec3::new(FP::from_int(i % 4) * fp!(0.9) - fp!(1.3), fp!(3) + FP::from_int(i) * fp!(0.6), FP::from_int(i % 3 - 1) * fp!(0.4));
        let e = match i % 4 {
            0 => spawn_sphere(&mut f, pos, fp!(0.3)),
            1 => spawn_capsule(&mut f, pos, fp!(0.3), fp!(0.2), turn),
            2 => spawn_box(&mut f, pos, v3!(0.3, 0.2, 0.3)),
            _ => spawn_hull(&mut f, &hulls, ROCK, pos, turn),
        };
        seen(&mut f, e);
    }
    (f, Scratch::with_hulls(hulls))
}

/// Pinned checksum. Update only for an intended behavior change, and say why
/// in the commit message.
const SENSOR_GOLDEN: u64 = 0xa4d16ff2f93fd0e0;

#[test]
fn golden_sensor_shower_replays_the_same_events_after_a_rollback() {
    let (mut f, mut sc) = shower();
    let mut history = Vec::new();
    for tick in 0..300 {
        // Predict eight ticks, roll back, and run them again for real.
        let snapshot = f.clone();
        if tick % 8 == 0 {
            let predicted: Vec<_> = (0..8)
                .map(|_| {
                    step(&mut f, &mut sc);
                    (events(&sc), f.checksum())
                })
                .collect();
            f = Frame::from_bytes(f.registry().clone(), &snapshot.to_bytes()).unwrap();
            history.extend(predicted);
        }
        step(&mut f, &mut sc);
        assert_eq!((events(&sc), f.checksum()), history[tick], "tick {tick}");
    }
    let count = |kind| history[..300].iter().flat_map(|(events, _)| events).filter(|event| event.2 == kind).count();
    assert!(count(TRIGGER_EXIT) > 15, "the bodies must fall through the zones");
    assert_eq!(count(TRIGGER_ENTER) - count(TRIGGER_EXIT), overlaps(&f).len());
    assert_eq!(f.checksum(), SENSOR_GOLDEN, "{:#018x}: only update for an intended behavior change", f.checksum());
}

#[test]
fn a_sleeping_sensor_needs_no_support_from_external_geometry() {
    for sensor in [true, false] {
        let mut f = sensor_frame();
        let terrain = StaticContactObject { entity: f.spawn(), friction: FP::ZERO, restitution: FP::ZERO, layer: 1, mask: !0 };
        let sleeper = spawn_sphere(&mut f, v3!(0, 5, 0), FP::HALF);
        f.get_mut::<Body>(sleeper).unwrap().sleep = SLEEP_FLAG;
        if sensor {
            f.get_mut::<Collider>(sleeper).unwrap().flags = COLLIDER_SENSOR;
        }
        let result = step_with_static_contacts(&mut f, &mut Scratch::new(), &[terrain], &mut |_, _, _| Ok::<_, ()>(()));
        let expected = if sensor { Ok(()) } else { Err(StaticContactError::UnsupportedSleepingSupport(sleeper)) };
        assert_eq!(result, expected);
    }
}

#[test]
fn touching_counts_and_boxes_overlap_only_where_the_solids_do() {
    let sensed = |a: Shape, b: Shape, pos: FPVec3, turn: FPQuat| {
        let mut f = sensor_frame();
        spawn_body(&mut f, Body::new_static(FPVec3::ZERO), Collider::new(a).sensor());
        spawn_body(&mut f, Body::new_static(pos).with_rotation(turn), Collider::new(b));
        step(&mut f, &mut Scratch::new());
        overlaps(&f).len() == 1
    };
    let (ball, block) = (Shape::sphere(FP::HALF), cube(FP::HALF));
    for shape in [ball, block] {
        assert!(sensed(shape, shape, v3!(1, 0, 0), FPQuat::IDENTITY));
        assert!(!sensed(shape, shape, v3!(1.001, 0, 0), FPQuat::IDENTITY));
    }
    // The bounding boxes overlap here and the solids do not.
    assert!(!sensed(ball, ball, v3!(0.6, 0.6, 0.6), FPQuat::IDENTITY));
    let eighth = FPQuat::from_axis_angle(FPVec3::Y, FP::HALF_PI / 2);
    assert!(!sensed(block, block, v3!(1.1, 0, 1.1), eighth));
    assert!(sensed(block, block, v3!(0.8, 0, 0.8), eighth));
}

#[test]
fn events_follow_the_entity_order_whatever_the_component_order() {
    let sensed = |order: [usize; 6]| {
        let mut f = sensor_frame();
        let entities: Vec<Entity> = order.iter().map(|_| f.spawn()).collect();
        for i in order {
            let collider = Collider::new(Shape::sphere(FP::ONE));
            f.add(entities[i], Body::new_static(FPVec3::new(FP::from_ratio(i as i64, 10), FP::ZERO, FP::ZERO)));
            f.add(entities[i], if i % 2 == 0 { collider.sensor() } else { collider });
        }
        let mut sc = Scratch::new();
        step(&mut f, &mut sc);
        events(&sc)
    };
    let log = sensed([0, 1, 2, 3, 4, 5]);
    assert_eq!(log, sensed([5, 4, 3, 2, 1, 0]));
    assert!(log.windows(2).all(|pair| (pair[0].0.index, pair[0].1.index) < (pair[1].0.index, pair[1].1.index)));
    // All 15 pairs but the 3 between two solids.
    assert_eq!(log.len(), 12);
}
