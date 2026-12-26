//! A hard hit on a body that rests on something presses the body under it between two
//! contacts. The few solver sweeps do not converge along such a chain, so both leave
//! upward. Each body of the chain is then held back once more, support first.

use orr_fp::{FPVec3, FP};

use crate::solver::{rel_vel, Constraint, ContactPt, Vw};
use crate::types::PhysicsConfig;

/// Closing speed that makes a contact between two dynamic bodies a hit.
const HIT_SPEED: FP = FP::ONE;

#[derive(Default)]
pub(crate) struct Squeeze {
    /// Upper body of every hit of this tick.
    hits: Vec<u32>,
    /// Per body: contacts between it and something immovable below.
    depth: Vec<u32>,
    /// Per body: a hit presses on it.
    pressed: Vec<bool>,
    /// (depth of the lower body, contact, `a` is the lower body).
    supports: Vec<(u32, u32, bool)>,
    /// The contacts under the hits as (index, `a` is the lower body), support first.
    pub(crate) order: Vec<(u32, bool)>,
}

/// The body below, the body above and whether `a` is the one below, or `None` for a contact
/// that holds no weight. Bouncing contacts are left to the restitution pass.
fn ends(c: &Constraint, gravity: FPVec3, least: FP) -> Option<(usize, usize, bool)> {
    let up = -c.normal.dot(gravity);
    if c.restitution != FP::ZERO || up.abs() <= least {
        return None;
    }
    let (a, b) = (c.a as usize, c.b as usize);
    Some(if up > FP::ZERO { (a, b, true) } else { (b, a, false) })
}

/// Half of gravity: a contact steeper than 60 degrees holds no weight.
fn least_support(gravity: FPVec3) -> FP {
    gravity.length() * FP::HALF
}

impl Squeeze {
    /// Marks the contacts between dynamic bodies that carry a hit: they close fast, or they
    /// did on an earlier tick and they or the body under them still overlap deeply.
    pub(crate) fn find_hits(&mut self, cons: &mut [Constraint], pool: &[ContactPt], vw: &[Vw], cfg: &PhysicsConfig) {
        self.hits.clear();
        let least = least_support(cfg.gravity);
        // past the overlap a resting contact keeps
        let limit = -cfg.linear_slop - cfg.linear_slop * FP::HALF;
        let points = |c: &Constraint| &pool[c.first as usize..(c.first + c.count) as usize];
        let deep = |c: &Constraint| points(c).iter().any(|p| p.sep < limit);
        // `pressed` holds here the bodies that overlap their support deeply
        self.pressed.clear();
        self.pressed.resize(vw.len(), false);
        for c in cons.iter() {
            let Some((_, upper, _)) = ends(c, cfg.gravity, least) else { continue };
            if deep(c) {
                self.pressed[upper] = true;
            }
        }
        for c in cons {
            let held = c.squeezed;
            c.squeezed = false;
            if c.ima == FP::ZERO || c.imb == FP::ZERO {
                continue;
            }
            let Some((lower, upper, _)) = ends(c, cfg.gravity, least) else { continue };
            let (va, vb) = (&vw[c.a as usize], &vw[c.b as usize]);
            c.squeezed = (held && (self.pressed[lower] || deep(c)))
                || points(c).iter().any(|p| rel_vel(va, vb, c.normal, &p.rows[0]) < -HIT_SPEED);
            if c.squeezed {
                self.hits.push(upper as u32);
            }
        }
    }

    /// Fills `order` from the contacts of one substep. `bodies` is the body count.
    pub(crate) fn sort_supports(&mut self, cons: &[Constraint], gravity: FPVec3, bodies: usize) {
        self.order.clear();
        if self.hits.is_empty() {
            return;
        }
        let least = least_support(gravity);
        self.measure_depths(cons, gravity, least, bodies);
        self.supports.clear();
        for (k, c) in cons.iter().enumerate() {
            let Some((lower, upper, a_lower)) = ends(c, gravity, least) else { continue };
            let movable = if a_lower { c.imb } else { c.ima } != FP::ZERO;
            // only a chain that ends on something immovable squeezes
            if movable && self.depth[lower] != u32::MAX && self.depth[lower] < self.depth[upper] {
                self.supports.push((self.depth[lower], k as u32, a_lower));
            }
        }
        self.supports.sort_unstable();
        self.pressed.clear();
        self.pressed.resize(bodies, false);
        for &i in &self.hits {
            self.pressed[i as usize] = true;
        }
        for &(_, k, a_lower) in self.supports.iter().rev() {
            let c = &cons[k as usize];
            let (lower, upper) = if a_lower { (c.a, c.b) } else { (c.b, c.a) };
            if self.pressed[upper as usize] {
                self.pressed[lower as usize] = true;
                self.order.push((k, a_lower));
            }
        }
        self.order.reverse();
    }

    /// Fills `depth`; a body with no chain down to something immovable stays at `u32::MAX`.
    fn measure_depths(&mut self, cons: &[Constraint], gravity: FPVec3, least: FP, bodies: usize) {
        self.depth.clear();
        self.depth.resize(bodies, u32::MAX);
        for c in cons {
            if c.ima == FP::ZERO {
                self.depth[c.a as usize] = 0;
            }
            if c.imb == FP::ZERO {
                self.depth[c.b as usize] = 0;
            }
        }
        let mut changed = true;
        while changed {
            changed = false;
            for c in cons {
                let Some((lower, upper, _)) = ends(c, gravity, least) else { continue };
                let next = self.depth[lower].saturating_add(1);
                if next < self.depth[upper] {
                    self.depth[upper] = next;
                    changed = true;
                }
            }
        }
    }
}
