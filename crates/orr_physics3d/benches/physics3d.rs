//! Bench: cost of one 3D physics `step`.
//!
//! - `mixed_settling_*`: spheres, boxes and capsules (a third each) dropped
//!   into a walled arena, 90 ticks in: everything is awake, contacts and
//!   warm starting are active (the all-awake worst case).
//! - `mixed_settled_*`: the same pile after 600 ticks with sleeping off:
//!   everything is awake and resting on each other.
//! - `field_sleeping_*`: bodies scattered as small separate groups on a
//!   floor, after 900 ticks with sleeping on (almost everything asleep: the
//!   typical game case). A connected pile is one sleep island and stays
//!   awake as long as any body in it moves.
//! - `rollback8_*`: the 8-tick resimulation a rollback would pay.
//! - `hull_settling_*`, `hull_settled_*`: the mixed pile arena filled with
//!   small hulls (cube, tetrahedron, wedge, 24 point rock), at 90 and 600 ticks.
//! - `hull_mixed_settling_*`: half hulls, half spheres, boxes and capsules.
//! - `hull_round_settled_*`: hulls at the face limit (the hull worst case).
#[path = "../tests/common/mod.rs"]
mod common;

use std::sync::Arc;

use common::hulls::{bench_hull_pile, round_hulls, sample_hulls};
use common::scenes::{bench_field, bench_pile};
use criterion::{criterion_group, criterion_main, Criterion};
use orr_ecs::Frame;
use orr_physics3d::{step, HullSet, Scratch};

fn tick(f: &mut Frame, sc: &mut Scratch) {
    let t = f.tick() + 1;
    f.set_tick(t);
    step(f, sc);
}

fn warmed(n: i32, sleeping: bool, ticks: u32) -> Frame {
    run_warm(bench_pile(n, sleeping), ticks)
}

fn warmed_field(n: i32, ticks: u32) -> Frame {
    run_warm(bench_field(n, true), ticks)
}

fn run_warm(f: Frame, ticks: u32) -> Frame {
    run_warm_with(f, Scratch::new(), ticks)
}

fn run_warm_with(mut f: Frame, mut sc: Scratch, ticks: u32) -> Frame {
    for _ in 0..ticks {
        tick(&mut f, &mut sc);
    }
    f
}

/// Steps forever, but returns to the warmed-up snapshot every 100 steps so
/// the measured state does not drift.
fn bench_step(c: &mut Criterion, name: &str, f: Frame) {
    bench_step_with(c, name, f, Scratch::new());
}

fn bench_step_with(c: &mut Criterion, name: &str, mut f: Frame, mut sc: Scratch) {
    let snapshot = f.clone();
    let mut n = 0u32;
    c.bench_function(name, |b| {
        b.iter(|| {
            if n % 100 == 0 {
                f.copy_from(&snapshot);
            }
            n += 1;
            tick(&mut f, &mut sc);
        })
    });
}

fn bench_resim(c: &mut Criterion, name: &str, mut f: Frame) {
    let mut sc = Scratch::new();
    let snapshot = f.clone();
    c.bench_function(name, |b| {
        b.iter(|| {
            f.copy_from(&snapshot);
            for _ in 0..8 {
                tick(&mut f, &mut sc);
            }
        })
    });
}

fn benches(c: &mut Criterion) {
    for n in [500, 1000] {
        bench_step(c, &format!("mixed_settling_{n}"), warmed(n, false, 90));
    }
    for n in [500, 1000] {
        bench_step(c, &format!("mixed_settled_{n}"), warmed(n, false, 600));
    }
    for n in [500, 1000] {
        bench_step(c, &format!("field_sleeping_{n}"), warmed_field(n, 900));
    }
    bench_resim(c, "rollback8_mixed_settling_1000", warmed(1000, false, 90));
    bench_resim(c, "rollback8_field_sleeping_1000", warmed_field(1000, 900));
}

fn bench_hulls(c: &mut Criterion, name: &str, hulls: &Arc<HullSet>, mixed: bool, ticks: u32) {
    let start = bench_hull_pile(hulls, 500, false, mixed);
    let warm = run_warm_with(start, Scratch::with_hulls(hulls.clone()), ticks);
    bench_step_with(c, name, warm, Scratch::with_hulls(hulls.clone()));
}

fn hull_benches(c: &mut Criterion) {
    let small = sample_hulls();
    bench_hulls(c, "hull_settling_500", &small, false, 90);
    bench_hulls(c, "hull_settled_500", &small, false, 600);
    bench_hulls(c, "hull_mixed_settling_500", &small, true, 90);
    bench_hulls(c, "hull_round_settled_500", &round_hulls(), false, 600);
}

criterion_group!(physics3d, benches, hull_benches);
criterion_main!(physics3d);
