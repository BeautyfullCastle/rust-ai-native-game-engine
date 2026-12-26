//! Shared setup of the non-sphere terrain tests.
#![allow(dead_code)]
use orr_ecs::{ComponentRegistryBuilder, Entity, Frame};
use orr_fp::{fp, FPQuat, FPVec3, FP};
use orr_physics3d::{Body, Collider, Scratch, Shape};
use orr_terrain::Terrain;
use orr_terrain_physics3d::*;

pub fn v(x: FP, y: FP, z: FP) -> FPVec3 {
    FPVec3::new(x, y, z)
}

/// A square heightfield of `side` vertices at the origin.
pub fn terrain(
    side: u32,
    spacing: FP,
    height: impl Fn(u32, u32) -> FP,
    hole: impl Fn(u32, u32) -> bool,
) -> Terrain {
    let heights = (0..side * side).map(|i| height(i % side, i / side)).collect();
    let cells = side - 1;
    let holes = (0..cells * cells)
        .map(|i| hole(i % cells, i / cells))
        .collect();
    Terrain::new(
        "tests/shapes.thf".into(),
        side,
        side,
        [FP::ZERO; 2],
        spacing,
        heights,
        holes,
    )
    .unwrap()
}

pub fn flat(side: u32, spacing: FP) -> Terrain {
    terrain(side, spacing, |_, _| FP::ZERO, |_, _| false)
}

pub fn frame(t: &Terrain, friction: FP, restitution: FP) -> Frame {
    let mut r = ComponentRegistryBuilder::new();
    orr_physics3d::register(&mut r);
    register(&mut r);
    let mut f = Frame::new(r.build());
    orr_physics3d::init(&mut f, terrain_config());
    admit_heightfield(
        &mut f,
        &t.cook(),
        t.revision(),
        HeightfieldCollider {
            revision: t.revision(),
            friction,
            restitution,
            layer: 2,
            mask: 1,
        },
    )
    .unwrap();
    f
}

/// Dynamic body that collides with the terrain, unit density up to mass 4.
pub fn body(f: &mut Frame, shape: Shape, pos: FPVec3, rot: FPQuat) -> Entity {
    let mut b = Body::new_dynamic(pos, &shape, FP::ONE);
    if b.inv_mass < fp!(0.25) {
        b = Body::new_dynamic(pos, &shape, fp!(0.2));
    }
    b.rot = rot;
    orr_physics3d::spawn_body(f, b, Collider::new(shape).with_filter(1, 3))
}

pub fn cube() -> Shape {
    Shape::cuboid(FP::HALF, FP::HALF, FP::HALF)
}

pub fn capsule() -> Shape {
    Shape::capsule(FP::HALF, FP::HALF)
}

pub fn upright() -> FPQuat {
    FPQuat::IDENTITY
}

pub fn about(axis: FPVec3, degrees: i32) -> FPQuat {
    FPQuat::from_axis_angle(axis, FP::from_int(degrees) * FP::PI / fp!(180))
}

pub fn get(f: &Frame, e: Entity) -> Body {
    *f.get::<Body>(e).unwrap()
}

pub fn step(f: &mut Frame, scratch: &mut Scratch, ticks: u32) {
    for tick in 0..ticks {
        terrain_step(f, scratch).unwrap_or_else(|e| panic!("tick {tick}: {e}"));
    }
}

pub fn run(f: &mut Frame, ticks: u32) {
    step(f, &mut Scratch::new(), ticks);
}
