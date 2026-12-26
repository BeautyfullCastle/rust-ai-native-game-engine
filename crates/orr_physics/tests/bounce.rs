//! Restitution bounces from every height, and position correction adds no bounce.
use orr_ecs::{ComponentRegistryBuilder, Frame};
use orr_fp::{fp, FPVec2, FP};
use orr_physics::{init, register, spawn_body, step, Body, Collider, PhysicsConfig, Scratch, Shape};

const SHAPES: [&str; 5] = ["circle", "box", "capsule", "flat capsule", "hexagon"];

fn new_frame() -> Frame {
    let mut b = ComponentRegistryBuilder::new();
    register(&mut b);
    let mut f = Frame::new(b.build());
    init(&mut f, PhysicsConfig::default());
    let floor = Body::new_static(FPVec2::new(FP::ZERO, -FP::HALF), FP::ZERO);
    spawn_body(&mut f, floor, Collider::new(Shape::box_shape(fp!(200), FP::HALF)));
    f
}

/// Shape, height of its center at rest and angle.
fn shape_of(name: &str) -> (Shape, FP, FP) {
    match name {
        "circle" => (Shape::circle(fp!(0.4)), fp!(0.4), FP::ZERO),
        "box" => (Shape::box_shape(fp!(0.4), fp!(0.4)), fp!(0.4), FP::ZERO),
        "capsule" => (Shape::capsule(fp!(0.3), fp!(0.2)), fp!(0.5), FP::ZERO),
        "flat capsule" => (Shape::capsule(fp!(0.3), fp!(0.2)), fp!(0.2), FP::HALF_PI),
        _ => {
            let p: Vec<FPVec2> =
                (0..6).map(|k| FPVec2::from_angle(FP::TWO_PI * FP::from_int(k) / FP::from_int(6)) * fp!(0.5)).collect();
            (Shape::polygon(&p).expect("hexagon"), fp!(0.433), FP::ZERO)
        }
    }
}

/// Highest point of the first bounce above the rest height, and the fall distance.
fn first_bounce(name: &str, height: FP, restitution: FP) -> (FP, FP) {
    let (shape, rest, angle) = shape_of(name);
    let mut f = new_frame();
    let body = Body::new_dynamic(FPVec2::new(FP::ZERO, height), &shape, FP::ONE).with_angle(angle);
    let e = spawn_body(&mut f, body, Collider::new(shape).with_restitution(restitution));
    let mut sc = Scratch::new();
    let mut events = Vec::new();
    let (mut landed, mut rise) = (false, FP::ZERO);
    for tick in 0..400 {
        f.set_tick(tick + 1);
        step(&mut f, &mut sc, &mut events);
        let b = *f.get::<Body>(e).expect("body");
        let h = b.pos.y - rest;
        if landed && b.vel.y <= FP::ZERO && rise > fp!(0.05) {
            break;
        }
        landed |= h < fp!(0.03);
        if landed {
            rise = rise.max(h);
        }
    }
    assert!(landed, "{name} never landed");
    (rise, height - rest)
}

fn assert_bounce(name: &str, height: FP) {
    let (rise, fall) = first_bounce(name, height, fp!(0.8));
    let ideal = fp!(0.64) * fall;
    assert!(rise > ideal * fp!(0.85) && rise < ideal * fp!(1.15), "{name} from {height} rose {rise}, ideal {ideal}");
}

#[test]
fn restitution_bounces_every_shape_from_every_height() {
    for name in SHAPES {
        for height in [fp!(1), fp!(2), fp!(6), fp!(12)] {
            assert_bounce(name, height);
        }
    }
}

#[test]
fn restitution_does_not_depend_on_the_tick_phase_of_the_impact() {
    for k in 10..=120 {
        assert_bounce("circle", FP::from_ratio(k, 10));
    }
}

#[test]
fn a_fast_landing_without_restitution_does_not_bounce() {
    for name in SHAPES {
        for height in [fp!(1), fp!(2), fp!(6), fp!(12), fp!(18)] {
            let (rise, _) = first_bounce(name, height, FP::ZERO);
            assert!(rise < fp!(0.04), "{name} from {height} rose {rise}");
        }
    }
}

#[test]
fn an_overlap_at_spawn_separates_without_a_launch() {
    for name in SHAPES {
        let (shape, rest, angle) = shape_of(name);
        for depth in [fp!(0.1), fp!(0.2), fp!(0.4)] {
            let mut f = new_frame();
            let body = Body::new_dynamic(FPVec2::new(FP::ZERO, rest - depth), &shape, FP::ONE).with_angle(angle);
            let e = spawn_body(&mut f, body, Collider::new(shape));
            let mut sc = Scratch::new();
            let mut events = Vec::new();
            for tick in 0..240 {
                f.set_tick(tick + 1);
                step(&mut f, &mut sc, &mut events);
                let y = f.get::<Body>(e).expect("body").pos.y;
                assert!(y < rest + fp!(0.02), "{name} launched from depth {depth}: {y}");
            }
            let y = f.get::<Body>(e).expect("body").pos.y;
            assert!(y > rest - fp!(0.02), "{name} did not separate from depth {depth}: {y}");
        }
    }
}
