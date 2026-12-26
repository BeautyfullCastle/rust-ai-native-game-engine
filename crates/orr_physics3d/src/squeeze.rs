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
    /// Every contact that holds weight.
    edges: Vec<Support>,
    /// (depth of the lower body, edge) of the contacts to hold.
    supports: Vec<(u32, u32)>,
    /// The contacts under the hits as (index, `a` is the lower body), support first.
    pub(crate) order: Vec<(u32, bool)>,
}

#[derive(Clone, Copy)]
struct Support {
    lower: u32,
    upper: u32,
    contact: u32,
    a_lower: bool,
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
        let any_held = cons.iter().any(|c| c.squeezed);
        for c in cons.iter().filter(|_| any_held) {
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
        self.edges.clear();
        self.edges.extend(cons.iter().enumerate().filter_map(|(k, c)| {
            let (lower, upper, a_lower) = ends(c, gravity, least)?;
            Some(Support { lower: lower as u32, upper: upper as u32, contact: k as u32, a_lower })
        }));
        // only what lies under a hit matters, which is usually a small part of the scene
        self.press_hits(bodies);
        let mut changed = true;
        while changed {
            changed = false;
            for e in &self.edges {
                if self.pressed[e.upper as usize] && !self.pressed[e.lower as usize] {
                    self.pressed[e.lower as usize] = true;
                    changed = true;
                }
            }
        }
        let pressed = &self.pressed;
        self.edges.retain(|e| pressed[e.upper as usize]);
        self.measure_depths(cons, bodies);
        self.supports.clear();
        for (i, e) in self.edges.iter().enumerate() {
            let c = &cons[e.contact as usize];
            let movable = if e.a_lower { c.imb } else { c.ima } != FP::ZERO;
            let (below, above) = (self.depth[e.lower as usize], self.depth[e.upper as usize]);
            // only a chain that ends on something immovable squeezes (`u32::MAX` is never below)
            if movable && below < above {
                self.supports.push((below, i as u32));
            }
        }
        self.supports.sort_unstable();
        self.press_hits(bodies);
        for &(_, i) in self.supports.iter().rev() {
            let e = self.edges[i as usize];
            if self.pressed[e.upper as usize] {
                self.pressed[e.lower as usize] = true;
                self.order.push((e.contact, e.a_lower));
            }
        }
        self.order.reverse();
    }

    fn press_hits(&mut self, bodies: usize) {
        self.pressed.clear();
        self.pressed.resize(bodies, false);
        for &i in &self.hits {
            self.pressed[i as usize] = true;
        }
    }

    /// Fills `depth`; a body with no chain down to something immovable stays at `u32::MAX`.
    fn measure_depths(&mut self, cons: &[Constraint], bodies: usize) {
        self.depth.clear();
        self.depth.resize(bodies, u32::MAX);
        for e in &self.edges {
            let c = &cons[e.contact as usize];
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
            for e in &self.edges {
                let next = self.depth[e.lower as usize].saturating_add(1);
                if next < self.depth[e.upper as usize] {
                    self.depth[e.upper as usize] = next;
                    changed = true;
                }
            }
        }
    }
}
