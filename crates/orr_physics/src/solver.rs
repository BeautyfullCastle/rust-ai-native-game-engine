//! Sequential impulse contact solver.
//!
//! Per contact point, `prepare` precomputes everything that does not
//! change during the iterations: the cross products `r x n` and `r x t`,
//! those products scaled by the inverse inertias, the effective masses and
//! the restitution/bias target. An iteration row then needs one fused
//! 4-term dot product for the relative velocity and a few multiplies to
//! apply the impulse. All arithmetic is integer `FP` math, in 64 bits (see
//! [`nmul`]); the dot products round once instead of once per term.

use orr_fp::{FPVec2, FP};

use crate::fastmath::{self, nmul};
use crate::collide::Xf;
use crate::types::PhysicsConfig;

/// Linear and angular velocity of one body during the solve.
#[derive(Clone, Copy, Default)]
pub(crate) struct Vw {
    pub v: FPVec2,
    pub w: FP,
}

/// One contact point of a manifold.
#[derive(Clone, Copy, Default)]
pub(crate) struct ContactPt {
    pub point: FPVec2,
    pub sep: FP,
    pub id: u32,
    /// Accumulated normal impulse (warm-start value before the solve).
    pub jn: FP,
    /// Accumulated friction impulse.
    pub jt: FP,
    // Derived by `prepare`.
    rna: FP,
    rnb: FP,
    rta: FP,
    rtb: FP,
    wna: FP,
    wnb: FP,
    wta: FP,
    wtb: FP,
    normal_mass: FP,
    tangent_mass: FP,
    target: FP,
    /// Separating speed restitution asks for (0 for none).
    rest: FP,
    /// Impulse of [`restitute`], on top of `jn` and not warm started.
    jr: FP,
    /// True once an iteration needed a normal impulse here.
    hit: bool,
    /// Separating speed the position correction asks for, and its impulse.
    push: FP,
    jp: FP,
}

/// A manifold between bodies `a` and `b` (indices into the gathered
/// arrays, `a < b`), normal pointing from `a` to `b`.
#[derive(Clone, Copy, Default)]
pub(crate) struct Constraint {
    pub a: u32,
    pub b: u32,
    pub count: u32,
    pub ima: FP,
    pub iia: FP,
    pub imb: FP,
    pub iib: FP,
    pub normal: FPVec2,
    pub friction: FP,
    pub restitution: FP,
    pub pts: [ContactPt; 2],
    // Derived by `prepare`: the normal scaled by the inverse masses.
    pub nax: FP,
    pub nay: FP,
    pub nbx: FP,
    pub nby: FP,
}

/// `(a0*b0 + a1*b1 + a2*b2 + a3*b3) >> 16` with one rounding, in 64 bits
/// (see [`nmul`] for the range assumption; the sum is checked the same way).
#[inline(always)]
fn dot4(a: [FP; 4], b: [FP; 4]) -> FP {
    let [a0, a1, a2, a3] = a.map(FP::raw);
    let [b0, b1, b2, b3] = b.map(FP::raw);
    debug_assert!(
        a0.checked_mul(b0)
            .zip(a1.checked_mul(b1))
            .zip(a2.checked_mul(b2).zip(a3.checked_mul(b3)))
            .and_then(|((p0, p1), (p2, p3))| p0.checked_add(p1)?.checked_add(p2)?.checked_add(p3))
            .is_some(),
        "orr_physics: solver dot product out of range"
    );
    let s = a0.wrapping_mul(b0).wrapping_add(a1.wrapping_mul(b1)).wrapping_add(a2.wrapping_mul(b2)).wrapping_add(a3.wrapping_mul(b3));
    FP::from_raw(s >> 16)
}

#[inline(always)]
fn neg(x: FP) -> FP {
    FP::from_raw(-x.raw())
}

/// Fills the derived fields and warm starts `vw`. Returns true if some point
/// is deep enough that [`push`] has work.
pub(crate) fn prepare(cons: &mut [Constraint], xfs: &[Xf], vw: &mut [Vw], cfg: &PhysicsConfig) -> bool {
    let mut correcting = false;
    let inv_dt = fastmath::div(FP::ONE, cfg.dt);
    for c in cons.iter_mut() {
        let (a, b) = (c.a as usize, c.b as usize);
        let (pa, pb) = (xfs[a].p, xfs[b].p);
        let (nx, ny) = (c.normal.x, c.normal.y);
        let (ima, iia, imb, iib) = (c.ima, c.iia, c.imb, c.iib);
        c.nax = nmul(nx, ima);
        c.nay = nmul(ny, ima);
        c.nbx = nmul(nx, imb);
        c.nby = nmul(ny, imb);
        // no warm start yet: restitution must see the velocities the tick started with
        let (va, vb) = (vw[a], vw[b]);
        // gravity still to close the pair: only dynamic bodies fall
        let fall = |im: FP| if im > FP::ZERO { nmul(cfg.gravity.x, nx) + nmul(cfg.gravity.y, ny) } else { FP::ZERO };
        let closing = fall(ima) - fall(imb);
        for k in 0..c.count as usize {
            let p = &mut c.pts[k];
            let ra = p.point - pa;
            let rb = p.point - pb;
            p.rna = nmul(ra.x, ny) - nmul(ra.y, nx);
            p.rnb = nmul(rb.x, ny) - nmul(rb.y, nx);
            // ra x t = -(ra . n) with t = (ny, -nx).
            p.rta = neg(nmul(ra.x, nx) + nmul(ra.y, ny));
            p.rtb = neg(nmul(rb.x, nx) + nmul(rb.y, ny));
            p.wna = nmul(iia, p.rna);
            p.wnb = nmul(iib, p.rnb);
            p.wta = nmul(iia, p.rta);
            p.wtb = nmul(iib, p.rtb);
            let kn = ima + imb + nmul(p.wna, p.rna) + nmul(p.wnb, p.rnb);
            p.normal_mass = if kn > FP::ZERO { fastmath::div(FP::ONE, kn) } else { FP::ZERO };
            let kt = ima + imb + nmul(p.wta, p.rta) + nmul(p.wtb, p.rtb);
            p.tangent_mass = if kt > FP::ZERO { fastmath::div(FP::ONE, kt) } else { FP::ZERO };

            let vn0 = dot4([vb.v.x - va.v.x, vb.v.y - va.v.y, vb.w, neg(va.w)], [nx, ny, p.rnb, p.rna]);
            let bias = if p.sep >= FP::ZERO {
                nmul(p.sep, inv_dt)
            } else {
                nmul(nmul(cfg.baumgarte, (p.sep + cfg.linear_slop).min(FP::ZERO)), inv_dt).max(-cfg.max_correction_speed)
            };
            p.rest = if c.restitution > FP::ZERO && vn0 < -cfg.restitution_threshold {
                // the speed where it reaches the surface, not the one a gap before it
                let speed = if p.sep > FP::ZERO && closing > FP::ZERO {
                    (nmul(vn0, vn0) + nmul(closing + closing, p.sep)).sqrt()
                } else {
                    -vn0
                };
                nmul(c.restitution, speed)
            } else {
                FP::ZERO
            };
            (p.jr, p.hit) = (FP::ZERO, false);
            // penetration is corrected by `push` only, so it never stays in the velocity
            p.target = if p.sep <= FP::ZERO { FP::ZERO } else { -bias };
            // a bouncing point leaves by itself; lifting it as well would add height
            p.push = if p.rest > FP::ZERO && p.sep <= FP::ZERO { FP::ZERO } else { -bias };
            p.jp = FP::ZERO;
            correcting |= p.push > p.target;
        }
    }
    warm_start(cons, vw);
    correcting
}

/// Applies the impulses of last tick, friction then normal.
fn warm_start(cons: &[Constraint], vw: &mut [Vw]) {
    for c in cons {
        let (a, b) = (c.a as usize, c.b as usize);
        let (mut va, mut vb) = (vw[a], vw[b]);
        for p in &c.pts[..c.count as usize] {
            let (jt, jn) = (p.jt, p.jn);
            va.v.x -= nmul(jt, c.nay) + nmul(jn, c.nax);
            va.v.y += nmul(jt, c.nax) - nmul(jn, c.nay);
            va.w -= nmul(jt, p.wta) + nmul(jn, p.wna);
            vb.v.x += nmul(jt, c.nby) + nmul(jn, c.nbx);
            vb.v.y += nmul(jn, c.nby) - nmul(jt, c.nbx);
            vb.w += nmul(jt, p.wtb) + nmul(jn, p.wnb);
        }
        vw[a] = va;
        vw[b] = vb;
    }
}

/// Sweeps of [`restitute`].
pub(crate) const RESTITUTION_SWEEPS: u32 = 4;

/// Lists the manifolds [`restitute`] has work on, so its sweeps skip the rest of a pile.
pub(crate) fn bouncing(cons: &[Constraint], out: &mut Vec<u32>) {
    out.clear();
    for (k, c) in cons.iter().enumerate() {
        if c.pts[..c.count as usize].iter().any(|p| p.hit && p.rest != FP::ZERO) {
            out.push(k as u32);
        }
    }
}

/// Every point that needed an impulse and closed faster than the threshold leaves at
/// `restitution` times its impact speed. Runs after the move velocities are taken.
pub(crate) fn restitute(cons: &mut [Constraint], active: &[u32], vw: &mut [Vw]) {
    let n = active.len();
    for sweep in 0..RESTITUTION_SWEEPS {
        for k in 0..n {
            let c = &mut cons[active[if sweep & 1 == 0 { k } else { n - 1 - k }] as usize];
            let (a, b) = (c.a as usize, c.b as usize);
            let (mut va, mut vb) = (vw[a], vw[b]);
            let (nx, ny) = (c.normal.x, c.normal.y);
            for p in c.pts[..c.count as usize].iter_mut() {
                if !p.hit || p.rest == FP::ZERO {
                    continue;
                }
                let vn = dot4([vb.v.x - va.v.x, vb.v.y - va.v.y, vb.w, neg(va.w)], [nx, ny, p.rnb, p.rna]);
                let jr = (p.jr + nmul(p.normal_mass, p.rest - vn)).max(neg(p.jn));
                let lam = jr - p.jr;
                p.jr = jr;
                va.v.x -= nmul(lam, c.nax);
                va.v.y -= nmul(lam, c.nay);
                va.w -= nmul(lam, p.wna);
                vb.v.x += nmul(lam, c.nbx);
                vb.v.y += nmul(lam, c.nby);
                vb.w += nmul(lam, p.wnb);
            }
            vw[a] = va;
            vw[b] = vb;
        }
    }
}

/// Sweeps of [`push`].
pub(crate) const PUSH_SWEEPS: u32 = 2;

/// One sweep of the position correction over `vw`, the velocities the bodies move with.
pub(crate) fn push(cons: &mut [Constraint], vw: &mut [Vw]) {
    for c in cons.iter_mut() {
        let (a, b) = (c.a as usize, c.b as usize);
        let (mut va, mut vb) = (vw[a], vw[b]);
        let (nx, ny) = (c.normal.x, c.normal.y);
        for p in c.pts[..c.count as usize].iter_mut() {
            let vn = dot4([vb.v.x - va.v.x, vb.v.y - va.v.y, vb.w, neg(va.w)], [nx, ny, p.rnb, p.rna]);
            let new_jp = (p.jp + nmul(p.normal_mass, p.push - vn)).max(FP::ZERO);
            let lam = new_jp - p.jp;
            p.jp = new_jp;
            va.v.x -= nmul(lam, c.nax);
            va.v.y -= nmul(lam, c.nay);
            va.w -= nmul(lam, p.wna);
            vb.v.x += nmul(lam, c.nbx);
            vb.v.y += nmul(lam, c.nby);
            vb.w += nmul(lam, p.wnb);
        }
        vw[a] = va;
        vw[b] = vb;
    }
}

/// Runs `iterations` sweeps over all constraints (friction, then normal).
pub(crate) fn solve(cons: &mut [Constraint], vw: &mut [Vw], iterations: u32) {
    for _ in 0..iterations {
        for c in cons.iter_mut() {
            let (a, b) = (c.a as usize, c.b as usize);
            let (mut va, mut vb) = (vw[a], vw[b]);
            let (nx, ny) = (c.normal.x, c.normal.y);
            let (nax, nay, nbx, nby) = (c.nax, c.nay, c.nbx, c.nby);
            let count = c.count as usize;
            let friction = c.friction;
            for p in c.pts[..count].iter_mut() {
                // Friction along t = (ny, -nx).
                let vt = dot4([vb.v.x - va.v.x, va.v.y - vb.v.y, vb.w, neg(va.w)], [ny, nx, p.rtb, p.rta]);
                let max_f = nmul(friction, p.jn);
                let new_jt = (p.jt - nmul(p.tangent_mass, vt)).clamp(-max_f, max_f);
                let lam = new_jt - p.jt;
                p.jt = new_jt;
                va.v.x -= nmul(lam, nay);
                va.v.y += nmul(lam, nax);
                va.w -= nmul(lam, p.wta);
                vb.v.x += nmul(lam, nby);
                vb.v.y -= nmul(lam, nbx);
                vb.w += nmul(lam, p.wtb);
            }
            for p in c.pts[..count].iter_mut() {
                // Non-penetration along n.
                let vn = dot4([vb.v.x - va.v.x, vb.v.y - va.v.y, vb.w, neg(va.w)], [nx, ny, p.rnb, p.rna]);
                let new_jn = (p.jn + nmul(p.normal_mass, p.target - vn)).max(FP::ZERO);
                let lam = new_jn - p.jn;
                p.jn = new_jn;
                p.hit |= new_jn > FP::ZERO;
                va.v.x -= nmul(lam, nax);
                va.v.y -= nmul(lam, nay);
                va.w -= nmul(lam, p.wna);
                vb.v.x += nmul(lam, nbx);
                vb.v.y += nmul(lam, nby);
                vb.w += nmul(lam, p.wnb);
            }
            vw[a] = va;
            vw[b] = vb;
        }
    }
}
