//! Separate terrain checksum baseline; existing convex golden constants are unchanged.
use orr_ecs::{ComponentRegistryBuilder, Frame};
use orr_fp::{fp, FPVec3, FP};
use orr_physics3d::{Body, Collider, Scratch, Shape, SLEEP_FLAG};
use orr_terrain::Terrain;
use orr_terrain_physics3d::{
    admit_heightfield, register, terrain_config, terrain_step, HeightfieldCollider,
};

#[test]
fn golden_frame_owned_solid_and_hole_spheres() {
    let bytes = include_bytes!("../../../scenes/terrain/sphere_demo.orrt");
    let terrain = Terrain::load(bytes).unwrap();
    let mut registry = ComponentRegistryBuilder::new();
    orr_physics3d::register(&mut registry);
    register(&mut registry);
    let mut frame = Frame::new(registry.build());
    orr_physics3d::init(&mut frame, terrain_config());
    admit_heightfield(
        &mut frame,
        bytes,
        terrain.revision(),
        HeightfieldCollider {
            revision: terrain.revision(),
            friction: fp!(0.6),
            restitution: FP::ZERO,
            layer: 1,
            mask: u32::MAX,
        },
    )
    .unwrap();
    let shape = Shape::sphere(FP::HALF);
    let solid = orr_physics3d::spawn_body(
        &mut frame,
        Body::new_dynamic(FPVec3::new(fp!(-2), fp!(3), FP::ZERO), &shape, FP::ONE),
        Collider::new(shape),
    );
    let hole = orr_physics3d::spawn_body(
        &mut frame,
        Body::new_dynamic(FPVec3::new(fp!(2), fp!(3), fp!(1)), &shape, FP::ONE),
        Collider::new(shape),
    );
    let mut scratch = Scratch::new();
    let mut samples = Vec::new();
    for tick in 1..=240 {
        terrain_step(&mut frame, &mut scratch).unwrap();
        if [60, 120, 240].contains(&tick) {
            samples.push(frame.checksum());
        }
    }
    let grounded = frame.get::<Body>(solid).unwrap();
    assert!(grounded.pos.y >= fp!(0.48) && grounded.pos.y <= fp!(0.51));
    assert_ne!(grounded.sleep & SLEEP_FLAG, 0);
    assert!(frame.get::<Body>(hole).unwrap().pos.y < fp!(-20));
    println!("terrain solid/hole checksums at 60,120,240: {samples:016x?}");
    // New terrain-only baseline. Change only for an intentional behavior or
    // frame schema change; never rewrite the separate convex golden constants.
    assert_eq!(samples, [0x8d551ecfcd815005, 0x9c8701f6d712c0e7, 0xa7fc4ddbfbedeefe],
        "terrain golden changed; explain any intended update in the commit");
}

#[test]
fn golden_boxes_and_capsules_on_uneven_terrain() {
    let heights = (0..81)
        .map(|i| FP::from_int(i % 9 % 3 + i / 9 % 2) * fp!(0.25))
        .collect();
    let holes = (0..64).map(|i| i == 27).collect();
    let terrain = Terrain::new(
        "tests/golden_shapes.thf".into(),
        9,
        9,
        [FP::ZERO; 2],
        fp!(1.5),
        heights,
        holes,
    )
    .unwrap();
    let mut registry = ComponentRegistryBuilder::new();
    orr_physics3d::register(&mut registry);
    register(&mut registry);
    let mut frame = Frame::new(registry.build());
    // The 0.3 thick box needs more substeps than the default.
    let config = orr_physics3d::PhysicsConfig {
        substeps: 16,
        ..terrain_config()
    };
    orr_physics3d::init(&mut frame, config);
    admit_heightfield(
        &mut frame,
        &terrain.cook(),
        terrain.revision(),
        HeightfieldCollider {
            revision: terrain.revision(),
            friction: fp!(0.6),
            restitution: fp!(0.3),
            layer: 1,
            mask: u32::MAX,
        },
    )
    .unwrap();
    let shapes = [
        Shape::cuboid(FP::HALF, FP::HALF, FP::HALF),
        Shape::capsule(FP::HALF, fp!(0.4)),
        Shape::cuboid(fp!(0.8), fp!(0.3), fp!(0.5)),
    ];
    for i in 0..9 {
        let shape = shapes[i as usize % 3];
        let pos = FPVec3::new(
            fp!(3) + FP::from_int(i % 3) * fp!(2.2),
            fp!(2) + FP::from_int(i / 3) * fp!(1.7),
            fp!(4) + FP::from_int(i % 2) * fp!(1.3),
        );
        let mut body = Body::new_dynamic(pos, &shape, FP::ONE);
        body.rot = orr_fp::FPQuat::from_axis_angle(
            FPVec3::new(fp!(0.6), fp!(0.64), fp!(0.48)),
            FP::from_int(i) * fp!(0.7),
        );
        orr_physics3d::spawn_body(&mut frame, body, Collider::new(shape));
    }
    let mut scratch = Scratch::new();
    let mut samples = Vec::new();
    for tick in 1..=240 {
        terrain_step(&mut frame, &mut scratch).unwrap();
        if [60, 120, 240].contains(&tick) {
            samples.push(frame.checksum());
        }
    }
    println!("terrain box/capsule checksums at 60,120,240: {samples:016x?}");
    assert_eq!(
        samples,
        [0x3dfa14799597dff2, 0xbd6649597b10cffb, 0x264e248ef9a8054f],
        "terrain golden changed; explain any intended update in the commit"
    );
}
