//! Restitution bounces to the ideal height without adding energy, and position correction adds no bounce.
use orr_ecs::{ComponentRegistryBuilder, Frame};
use orr_fp::{fp, FPVec2, FrameRng, FP};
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
    assert!(rise > ideal * fp!(0.94) && rise < ideal * fp!(1.02), "{name} from {height} rose {rise}, ideal {ideal}");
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
fn a_perfect_bounce_does_not_gain_height() {
    for name in ["circle", "box", "capsule"] {
        for height in [fp!(1), fp!(3), fp!(6), fp!(12)] {
            let (shape, _, angle) = shape_of(name);
            let mut f = new_frame();
            let body = Body::new_dynamic(FPVec2::new(FP::ZERO, height), &shape, FP::ONE).with_angle(angle);
            let e = spawn_body(&mut f, body, Collider::new(shape).with_restitution(FP::ONE));
            let mut sc = Scratch::new();
            let mut events = Vec::new();
            let (mut bounces, mut up) = (0, false);
            for tick in 0..6000 {
                f.set_tick(tick + 1);
                step(&mut f, &mut sc, &mut events);
                let b = *f.get::<Body>(e).expect("body");
                if up && b.vel.y <= FP::ZERO {
                    assert!(b.pos.y < height * fp!(1.005), "{name} from {height} reached {} at bounce {bounces}", b.pos.y);
                    bounces += 1;
                    if bounces == 20 {
                        break;
                    }
                }
                up = b.vel.y > FP::ZERO;
            }
            assert_eq!(bounces, 20, "{name} from {height}");
        }
    }
}

#[test]
fn a_bouncy_pile_does_not_throw_bodies() {
    for seed in 0..8 {
        let mut f = new_frame();
        let mut rng = FrameRng::new(1000 + seed);
        let bodies: Vec<_> = (0..40)
            .map(|i| {
                let (shape, _, _) = shape_of(SHAPES[i % 3]);
                let pos = FPVec2::new(rng.range_fp(fp!(-2.5), fp!(2.5)), rng.range_fp(fp!(0.4), fp!(4)));
                let body = Body::new_dynamic(pos, &shape, FP::ONE).with_angle(rng.range_fp(fp!(-3), fp!(3)));
                spawn_body(&mut f, body, Collider::new(shape).with_restitution(fp!(0.8)))
            })
            .collect();
        let mut sc = Scratch::new();
        let mut events = Vec::new();
        for tick in 0..600 {
            f.set_tick(tick + 1);
            step(&mut f, &mut sc, &mut events);
            for &e in &bodies {
                let p = f.get::<Body>(e).expect("body").pos;
                assert!(p.y < fp!(6), "seed {seed} tick {tick}: thrown to {}", p.y);
            }
        }
        for &e in &bodies {
            let p = f.get::<Body>(e).expect("body").pos;
            assert!(p.y > FP::ZERO || p.x.abs() > fp!(200), "seed {seed}: under the floor at {p:?}");
        }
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
