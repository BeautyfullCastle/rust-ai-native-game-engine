//! The 3D physics tick: broad phase, narrow phase, sequential impulse
//! solver, integration and sleeping.
//!
//! Everything derived during a tick lives in [`Scratch`] and is rebuilt
//! from the `Frame` at the start of the next tick. The only state that
//! survives a tick is in the `Frame` itself (bodies with their sleep
//! state and the warm-starting cache), so rollback restores it exactly.
//!
//! The read phases work on the frame's dense component slices without
//! copying bodies or colliders. Only after the simulation is done does
//! the step write the results back, for the bodies that moved.

use std::sync::Arc;

use orr_ecs::{Component, Entity, Frame, FrameList};
use orr_fp::{FPMat3, FPQuat, FPVec3, FP};

use crate::collide::collide;
use crate::fastmath::{div, length, mul_round, sqrt};
use crate::geom::Xf;
use crate::hull::HullSet;
use crate::sensors::{self, OverlapPair, TriggerEvent};
use crate::solver::{self, BodyInv, Constraint, ContactPt, Vw};
use crate::squeeze::Squeeze;
use crate::static_contacts::{StaticContact, StaticContactBody, StaticContactError, StaticContactObject};
use crate::types::{
    BODY_KINEMATIC,
    Body, Collider, ContactCache, PhysicsConfig, PhysicsState, BODY_DYNAMIC, BODY_STATIC, SHAPE_BOX, SHAPE_HULL, SHAPE_SPHERE,
    SLEEP_FLAG,
};

/// Body has mass and is simulated as a dynamic body (asleep or not).
const F_DYN: u8 = 1;
/// Body sleeps: it is skipped by the solver and integration.
const F_ASLEEP: u8 = 2;
/// Body moves this tick (awake dynamic, or non-static with a velocity).
const F_ACTIVE: u8 = 4;

/// Sleeping bodies that still touch an awake body after this many wake
/// rounds are handled as immovable for the tick and wake up in the next.
const MAX_WAKE_ROUNDS: u32 = 3;

const NONE: u32 = u32::MAX;

/// A body in a contact island with one of this many times its mass or more gets a last pass over
/// its immovable contacts, so the heavy one does not press it through.
const HEAVY_RATIO: i32 = 16;

// one pass is enough for one contact; a corner pushed by one normal can need another
const DEPTH_SWEEPS: u32 = 4;

// cosine of about 25 degrees: nearly head on, so a pusher on a slope still pushes
const PRESS_ALIGNMENT: FP = FP::from_raw(58982);

/// Bounding box in sweep order, raw `FP` units.
#[derive(Clone, Copy, Default)]
struct SweepBox {
    min: [i64; 3],
    max: [i64; 3],
    idx: u32,
    layer: u32,
    mask: u32,
    /// Bit 0: sensor. Bit 1: dynamic body. Bit 2: moves this tick.
    flags: u32,
}

impl SweepBox {
    fn set_body_flags(&mut self, body: u8) {
        self.flags = (self.flags & 1) | (((body & F_DYN != 0) as u32) << 1) | (((body & F_ACTIVE != 0) as u32) << 2);
    }
}

/// Counts of the last [`step`], for tuning and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StepStats {
    /// Bodies with a collider.
    pub bodies: u32,
    /// Awake dynamic bodies (the ones the solver worked on).
    pub awake: u32,
    /// Sleeping dynamic bodies at the end of the tick.
    pub asleep: u32,
    /// Candidate pairs the broad phase produced.
    pub pairs: u32,
    /// Pairs that had at least one contact point.
    pub manifolds: u32,
    /// Contact points solved.
    pub points: u32,
}

/// Reusable per-tick working memory. Holds no state between ticks: every
/// buffer is cleared and refilled from the `Frame` on each [`step`], so a
/// `Scratch` can be shared across rollbacks and resimulations. Its handle to
/// the game's immutable [`HullSet`] is the one thing that stays.
#[derive(Default)]
pub struct Scratch {
    hulls: Option<Arc<HullSet>>,
    /// Bodies with body and collider, ascending by entity index.
    ents: Vec<Entity>,
    /// Slot of each body in the dense `Body` slice.
    bslot: Vec<u32>,
    /// Slot of each body in the dense `Collider` slice.
    cslot: Vec<u32>,
    perm_b: Vec<u32>,
    perm_c: Vec<u32>,
    flags: Vec<u8>,
    /// Indices of bodies that move this tick, ascending.
    movers: Vec<u32>,
    /// Entity index to body index (`NONE` if absent). Built only while
    /// something sleeps.
    slot_of_index: Vec<u32>,
    wake_ids: Vec<u32>,
    wake_single: Vec<u32>,
    xfs: Vec<Xf>,
    /// Bounding sphere radius per body.
    brad: Vec<FP>,
    sorted: Vec<SweepBox>,
    keys: Vec<(i64, u32)>,
    pairs: Vec<u64>,
    has_sensor: bool,
    sensor_pairs: Vec<u64>,
    new_overlaps: Vec<OverlapPair>,
    triggers: Vec<TriggerEvent>,
    cons: Vec<Constraint>,
    pool: Vec<ContactPt>,
    binv: Vec<BodyInv>,
    /// Velocities before the first substep of a static-contact step.
    start_vw: Vec<Vw>,
    vw: Vec<Vw>,
    /// Position and rotation vector accumulated over the substeps.
    pw: Vec<Vw>,
    /// Per mover: new sleep timer, and the island id if it falls asleep.
    mtimer: Vec<u32>,
    mslept: Vec<u32>,
    parent: Vec<u32>,
    imin: Vec<u32>,
    new_cache: Vec<ContactCache>,
    carried: Vec<ContactCache>,
    asleep_end: u32,
    /// External geometry scratch, rebuilt from admitted frame-bound objects.
    static_slots: Vec<bool>,
    /// (dynamic body, surface normal) of the depth-limited contacts it touches.
    ground: Vec<(u32, FPVec3)>,
    static_bodies: Vec<StaticContactBody>,
    static_points: Vec<StaticContact>,
    static_cache: Vec<ContactCache>,
    /// Per island root: the smallest inverse mass in the island.
    island_inv_mass: Vec<FP>,
    /// Per body: shares an island with a much heavier body.
    weighed: Vec<bool>,
    /// The immovable contacts of those bodies, solved once more.
    last_cons: Vec<Constraint>,
    current_binv: Vec<BodyInv>,
    joints: Vec<crate::joints::JointRow>,
    squeeze: Squeeze,
    /// Per body: held by a joint, so it does not fall asleep.
    held: Vec<bool>,
    /// External support seen in the incoming cache or any substep. Endpoint
    /// contacts clear this bit; a remaining bit prohibits sleep this tick.
    static_support_lost: Vec<bool>,
    /// Optional-provider gravity support, empty for the legacy/zero-gravity
    /// path. Only genuinely grounded dynamic islands may accrue sleep time.
    static_sleep_supported: Vec<bool>,
}

#[inline]
fn pair_key(lo: u32, hi: u32) -> u64 {
    ((lo as u64) << 32) | hi as u64
}

fn mix_friction(a: FP, b: FP) -> FP {
    if a == b || a == FP::ZERO || b == FP::ZERO {
        // Equal values keep their value; a frictionless side wins.
        return if a == b { a } else { FP::ZERO };
    }
    (a * b).sqrt()
}

impl Scratch {
    /// Creates empty working memory.
    pub fn new() -> Scratch {
        Scratch::default()
    }

    /// Working memory for a game with hull colliders. A step without the set
    /// gives hull colliders no contacts.
    pub fn with_hulls(hulls: Arc<HullSet>) -> Scratch {
        Scratch { hulls: Some(hulls), ..Scratch::default() }
    }

    /// The hull set given to [`Scratch::with_hulls`].
    pub fn hull_set(&self) -> Option<Arc<HullSet>> {
        self.hulls.clone()
    }

    pub(crate) fn hulls(&self) -> Option<&Arc<HullSet>> {
        self.hulls.as_ref()
    }

    /// Sensor enter and exit events of the last [`step`], in pair order.
    /// Empty unless the game called [`crate::register_sensors`].
    pub fn triggers(&self) -> &[TriggerEvent] {
        &self.triggers
    }

    pub(crate) fn clear_triggers(&mut self) {
        self.triggers.clear();
    }

    /// Counts of the last [`step`].
    pub fn stats(&self) -> StepStats {
        let awake = self
            .movers
            .iter()
            .zip(&self.mslept)
            .filter(|&(&i, &slept)| slept == 0 && self.flags[i as usize] & F_DYN != 0)
            .count() as u32;
        StepStats {
            bodies: self.ents.len() as u32,
            awake,
            asleep: self.asleep_end,
            pairs: self.pairs.len() as u32,
            manifolds: self.cons.len() as u32,
            points: self.cons.iter().map(|c| c.count).sum(),
        }
    }

    /// Orders the bodies by entity index and finds each one's dense slots.
    /// Only entities that have both a `Body` and a `Collider` take part.
    fn order_bodies(&mut self, be: &[Entity], ce: &[Entity]) {
        self.ents.clear();
        self.bslot.clear();
        self.cslot.clear();
        if be == ce {
            // Same entities in the same dense order (the usual case).
            if be.windows(2).all(|w| w[0].index < w[1].index) {
                for (i, &e) in be.iter().enumerate() {
                    self.ents.push(e);
                    self.bslot.push(i as u32);
                    self.cslot.push(i as u32);
                }
            } else {
                // Dense order depends on despawn history; sort it out.
                self.perm_b.clear();
                self.perm_b.extend(0..be.len() as u32);
                self.perm_b.sort_unstable_by_key(|&i| be[i as usize].index);
                for &i in &self.perm_b {
                    self.ents.push(be[i as usize]);
                    self.bslot.push(i);
                    self.cslot.push(i);
                }
            }
            return;
        }
        self.perm_b.clear();
        self.perm_b.extend(0..be.len() as u32);
        self.perm_b.sort_unstable_by_key(|&i| be[i as usize].index);
        self.perm_c.clear();
        self.perm_c.extend(0..ce.len() as u32);
        self.perm_c.sort_unstable_by_key(|&i| ce[i as usize].index);
        let (mut x, mut y) = (0, 0);
        while x < self.perm_b.len() && y < self.perm_c.len() {
            let (eb, ec) = (be[self.perm_b[x] as usize], ce[self.perm_c[y] as usize]);
            match eb.index.cmp(&ec.index) {
                core::cmp::Ordering::Less => x += 1,
                core::cmp::Ordering::Greater => y += 1,
                core::cmp::Ordering::Equal => {
                    if eb == ec {
                        self.ents.push(eb);
                        self.bslot.push(self.perm_b[x]);
                        self.cslot.push(self.perm_c[y]);
                    }
                    x += 1;
                    y += 1;
                }
            }
        }
    }

    /// Orders the bodies, classifies them (dynamic, asleep, moving) and
    /// applies the sleep wake rules that need no contacts: an awake body
    /// that still carries an island id, or a sleeping body with a velocity
    /// (both mean game code woke it), wakes its whole island.
    fn gather(&mut self, be: &[Entity], bd: &[Body], ce: &[Entity], cfg: &PhysicsConfig) {
        self.order_bodies(be, ce);
        self.static_support_lost.clear();
        self.static_sleep_supported.clear();
        let n = self.ents.len();
        let enabled = cfg.sleep_ticks != 0;
        self.flags.clear();
        self.wake_ids.clear();
        let mut any_asleep = false;
        for i in 0..n {
            let b = &bd[self.bslot[i] as usize];
            let moving = b.vel != FPVec3::ZERO || b.omega != FPVec3::ZERO;
            let mut f = 0u8;
            if b.kind == BODY_DYNAMIC && b.inv_mass > FP::ZERO {
                f |= F_DYN;
                if enabled && b.sleep & SLEEP_FLAG != 0 && !moving {
                    f |= F_ASLEEP;
                    any_asleep = true;
                } else {
                    f |= F_ACTIVE;
                    if b.island != 0 {
                        self.wake_ids.push(b.island);
                    }
                }
            } else if b.kind != BODY_STATIC && moving {
                f |= F_ACTIVE;
            }
            self.flags.push(f);
        }
        if any_asleep {
            let max = self.ents[n - 1].index as usize;
            self.slot_of_index.clear();
            self.slot_of_index.resize(max + 1, NONE);
            for (i, e) in self.ents.iter().enumerate() {
                self.slot_of_index[e.index as usize] = i as u32;
            }
            if !self.wake_ids.is_empty() {
                self.wake_single.clear();
                self.apply_wakes(bd);
            }
        }
        self.rebuild_movers();
    }

    fn rebuild_movers(&mut self) {
        self.movers.clear();
        for (i, &f) in self.flags.iter().enumerate() {
            if f & F_ACTIVE != 0 {
                self.movers.push(i as u32);
            }
        }
    }

    /// Wakes every sleeping body whose island id is in `wake_ids` and
    /// every body in `wake_single`.
    fn apply_wakes(&mut self, bd: &[Body]) {
        self.wake_ids.sort_unstable();
        self.wake_ids.dedup();
        if !self.wake_ids.is_empty() {
            for i in 0..self.ents.len() {
                if self.flags[i] & F_ASLEEP != 0 {
                    let id = bd[self.bslot[i] as usize].island;
                    if id != 0 && self.wake_ids.binary_search(&id).is_ok() {
                        self.flags[i] = (self.flags[i] & !F_ASLEEP) | F_ACTIVE;
                    }
                }
            }
        }
        for k in 0..self.wake_single.len() {
            let i = self.wake_single[k] as usize;
            if self.flags[i] & F_ASLEEP != 0 {
                self.flags[i] = (self.flags[i] & !F_ASLEEP) | F_ACTIVE;
            }
        }
    }

    /// A sleeping body loses its support when the other body of a cached
    /// contact no longer exists: wake it (and so its island).
    fn wake_orphans(&mut self, old_cache: &[ContactCache], bd: &[Body]) {
        self.wake_ids.clear();
        self.wake_single.clear();
        for c in old_cache {
            let sa = self.slot_of_index.get(c.a as usize).copied().unwrap_or(NONE);
            let sb = self.slot_of_index.get(c.b as usize).copied().unwrap_or(NONE);
            if (sa == NONE) == (sb == NONE) {
                continue;
            }
            let alive = if sa == NONE { sb } else { sa } as usize;
            if self.flags[alive] & F_ASLEEP != 0 {
                let id = bd[self.bslot[alive] as usize].island;
                if id != 0 {
                    self.wake_ids.push(id);
                } else {
                    self.wake_single.push(alive as u32);
                }
            }
        }
        if !self.wake_ids.is_empty() || !self.wake_single.is_empty() {
            self.apply_wakes(bd);
            self.rebuild_movers();
        }
    }

    /// Transforms and sweep boxes (grown by the contact margin).
    fn build_transforms(&mut self, bd: &[Body], cd: &[Collider], margin: FP) {
        let n = self.ents.len();
        self.xfs.clear();
        self.brad.clear();
        self.sorted.clear();
        self.has_sensor = false;
        for i in 0..n {
            let b = &bd[self.bslot[i] as usize];
            let c = &cd[self.cslot[i] as usize];
            let r = FPMat3::from_quat(b.rot);
            let xf = Xf { p: b.pos, r };
            let sh = &c.shape;
            let ext = match sh.kind {
                SHAPE_SPHERE => FPVec3::splat(sh.radius),
                SHAPE_BOX | SHAPE_HULL => FPVec3::new(
                    r.r0.abs().dot(sh.half),
                    r.r1.abs().dot(sh.half),
                    r.r2.abs().dot(sh.half),
                ),
                _ => FPVec3::new(r.r0.y.abs(), r.r1.y.abs(), r.r2.y.abs()) * sh.half.y + FPVec3::splat(sh.radius),
            } + FPVec3::splat(margin);
            let (lo, hi) = (b.pos - ext, b.pos + ext);
            self.has_sensor |= c.is_sensor();
            let mut sweep = SweepBox {
                min: [lo.x.raw(), lo.y.raw(), lo.z.raw()],
                max: [hi.x.raw(), hi.y.raw(), hi.z.raw()],
                idx: i as u32,
                layer: c.layer,
                mask: c.mask,
                flags: c.is_sensor() as u32,
            };
            sweep.set_body_flags(self.flags[i]);
            self.sorted.push(sweep);
            self.xfs.push(xf);
            self.brad.push(match sh.kind {
                SHAPE_SPHERE => sh.radius,
                SHAPE_BOX | SHAPE_HULL => length(sh.half),
                _ => sh.half.y + sh.radius,
            });
        }
    }

    /// Sort and sweep along the axis with the largest spread of box
    /// centers. Pairs come out sorted by `(lo, hi)` body index. A pair with a
    /// sensor goes to `sensor_pairs`, whether its bodies move or not.
    fn broad_phase(&mut self) {
        // A scene without sensors keeps the plain inner loop.
        if self.has_sensor {
            self.sweep::<true>();
        } else {
            self.sweep::<false>();
        }
    }

    fn sweep<const SENSORS: bool>(&mut self) {
        self.pairs.clear();
        self.sensor_pairs.clear();
        let n = self.sorted.len();
        if (self.movers.is_empty() && !SENSORS) || n < 2 {
            return;
        }
        // Axis of largest variance (ties: lowest axis).
        let mut best = (0usize, i128::MIN);
        for axis in 0..3 {
            let (mut s, mut s2) = (0i128, 0i128);
            for b in &self.sorted {
                let c = ((b.min[axis] + b.max[axis]) >> 1) as i128 >> 4;
                s += c;
                s2 += c * c;
            }
            let var = s2 * n as i128 - s * s;
            if var > best.1 {
                best = (axis, var);
            }
        }
        let ax = best.0;
        let (ay, az) = ((ax + 1) % 3, (ax + 2) % 3);
        self.keys.clear();
        for b in &self.sorted {
            self.keys.push((b.min[ax], b.idx));
        }
        self.keys.sort_unstable();
        for oi in 0..n {
            let a = self.sorted[self.keys[oi].1 as usize];
            for &(kmin, bi) in &self.keys[oi + 1..] {
                if kmin > a.max[ax] {
                    break;
                }
                let b = &self.sorted[bi as usize];
                let f = a.flags | b.flags;
                let sensor = SENSORS && f & 1 != 0;
                if (sensor || (f & 6) == 6)
                    && b.min[ay] <= a.max[ay]
                    && b.max[ay] >= a.min[ay]
                    && b.min[az] <= a.max[az]
                    && b.max[az] >= a.min[az]
                    && a.layer & b.mask != 0
                    && b.layer & a.mask != 0
                {
                    let (lo, hi) = if a.idx < b.idx { (a.idx, b.idx) } else { (b.idx, a.idx) };
                    if sensor {
                        self.sensor_pairs.push(pair_key(lo, hi));
                    } else {
                        self.pairs.push(pair_key(lo, hi));
                    }
                }
            }
        }
        self.pairs.sort_unstable();
        if SENSORS {
            self.sensor_pairs.sort_unstable();
        }
    }

    /// Tests the sensor pairs at the poses the tick started with and compares
    /// them with the overlaps of the last tick.
    fn sense(&mut self, cd: &[Collider], old: &[OverlapPair]) {
        self.new_overlaps.clear();
        for &key in &self.sensor_pairs {
            let (lo, hi) = ((key >> 32) as usize, (key & 0xffff_ffff) as usize);
            let shape = |i: usize| &cd[self.cslot[i] as usize].shape;
            let (first, second) = if shape(lo).kind <= shape(hi).kind { (lo, hi) } else { (hi, lo) };
            if sensors::touch(shape(first), &self.xfs[first], shape(second), &self.xfs[second], self.hulls.as_deref()) {
                self.new_overlaps.push(OverlapPair { a: self.ents[lo], b: self.ents[hi] });
            }
        }
        sensors::diff(old, &self.new_overlaps, &mut self.triggers);
    }

    fn inv_mass_of(&self, i: usize, bd: &[Body]) -> bool {
        self.flags[i] & (F_DYN | F_ASLEEP) == F_DYN && bd[self.bslot[i] as usize].inv_mass > FP::ZERO
    }

    fn narrow_phase(&mut self, cd: &[Collider], old_cache: &[ContactCache], margin: FP) {
        self.cons.clear();
        self.pool.clear();
        let mut ci = 0usize;
        for &key in &self.pairs {
            let (lo, hi) = ((key >> 32) as usize, (key & 0xffff_ffff) as usize);
            let reach = self.brad[lo] + self.brad[hi] + margin;
            if (self.xfs[hi].p - self.xfs[lo].p).length_sq() > reach * reach {
                continue;
            }
            let (ca, cb) = (&cd[self.cslot[lo] as usize], &cd[self.cslot[hi] as usize]);
            let (mut m, flip) = if ca.shape.kind <= cb.shape.kind {
                (collide(&ca.shape, &self.xfs[lo], &cb.shape, &self.xfs[hi], margin, self.hulls.as_deref()), false)
            } else {
                (collide(&cb.shape, &self.xfs[hi], &ca.shape, &self.xfs[lo], margin, self.hulls.as_deref()), true)
            };
            if m.count == 0 {
                continue;
            }
            if flip {
                m.normal = -m.normal;
            }
            let mut con = Constraint {
                a: lo as u32,
                b: hi as u32,
                normal: m.normal,
                friction: mix_friction(ca.friction, cb.friction),
                restitution: ca.restitution.max(cb.restitution),
                count: m.count as u32,
                first: self.pool.len() as u32,
                ..Constraint::default()
            };
            for k in 0..m.count {
                let mp = m.pts[k];
                self.pool.push(ContactPt { point: mp.point, sep: mp.sep, id: mp.id, ..ContactPt::default() });
            }
            let first = con.first as usize;
            // Warm start: `old_cache` and the pairs are both sorted by
            // (entity a, entity b, id), so one forward walk finds every
            // entry.
            let (ea, eb) = (self.ents[lo].index, self.ents[hi].index);
            while ci < old_cache.len() && (old_cache[ci].a, old_cache[ci].b) < (ea, eb) {
                ci += 1;
            }
            // by pair, not by feature: the touching features change while a hit is pushed out
            con.squeezed = old_cache[ci..].iter().take_while(|c| (c.a, c.b) == (ea, eb)).any(|c| c.squeezed != 0);
            let mut cj = ci;
            for k in 0..con.count as usize {
                let id = self.pool[first + k].id;
                while cj < old_cache.len() && (old_cache[cj].a, old_cache[cj].b) == (ea, eb) && old_cache[cj].id < id {
                    cj += 1;
                }
                if cj < old_cache.len() && (old_cache[cj].a, old_cache[cj].b, old_cache[cj].id) == (ea, eb, id) {
                    self.pool[first + k].jn = old_cache[cj].normal_impulse;
                    self.pool[first + k].jt = old_cache[cj].tangent_impulse;
                }
            }
            self.cons.push(con);
        }
    }

    /// Wakes the islands of sleeping bodies that touch a moving body.
    /// Returns true if any body woke (contacts must then be rebuilt).
    fn wake_touching(&mut self, bd: &[Body]) -> bool {
        self.wake_ids.clear();
        self.wake_single.clear();
        for c in &self.cons {
            for x in [c.a as usize, c.b as usize] {
                if self.flags[x] & F_ASLEEP != 0 {
                    let id = bd[self.bslot[x] as usize].island;
                    if id != 0 {
                        self.wake_ids.push(id);
                    } else {
                        self.wake_single.push(x as u32);
                    }
                }
            }
        }
        if self.wake_ids.is_empty() && self.wake_single.is_empty() {
            return false;
        }
        self.apply_wakes(bd);
        self.rebuild_movers();
        true
    }

    /// Damping and clamps for the movers; world inverse inertia for every
    /// body. Gravity is added per substep.
    fn integrate_velocities(&mut self, bd: &[Body], cfg: &PhysicsConfig) {
        let n = self.ents.len();
        self.vw.clear();
        self.vw.resize(n, Vw::default());
        self.binv.clear();
        for i in 0..n {
            let b = &bd[self.bslot[i] as usize];
            let mut bi = BodyInv { pos: b.pos, inv_mass: FP::ZERO, inv_inertia: FPMat3::ZERO };
            if self.inv_mass_of(i, bd) {
                bi.inv_mass = b.inv_mass;
                bi.inv_inertia = self.xfs[i].r.rotate_diag(b.inv_inertia);
            }
            self.binv.push(bi);
        }
        let (max_v, max_w) = (cfg.max_linear_speed, cfg.max_angular_speed);
        for &i in &self.movers {
            let i = i as usize;
            let b = &bd[self.bslot[i] as usize];
            let (mut v, mut w) = (b.vel, b.omega);
            if self.flags[i] & F_DYN != 0 {
                if b.linear_damping != FP::ZERO {
                    v = v * (FP::ONE - b.linear_damping * cfg.dt).max(FP::ZERO);
                }
                if b.angular_damping != FP::ZERO {
                    w = w * (FP::ONE - b.angular_damping * cfg.dt).max(FP::ZERO);
                }
                v = clamp_vec(v, max_v);
                w = clamp_vec(w, max_w);
            }
            self.vw[i] = Vw { v, w };
        }
    }

    /// The substep loop: gravity, targets from the current separations,
    /// warm start, sequential impulses, move the (workspace) positions, then
    /// relax the contacts that carried a position correction.
    fn run_substeps(&mut self, cfg: &PhysicsConfig) {
        let subs = cfg.substeps.max(1);
        // The substeps add up to exactly `dt`: the first `rem` are one raw
        // unit longer.
        let (base, rem) = (cfg.dt.raw() / subs as i64, cfg.dt.raw() % subs as i64);
        self.pw.clear();
        self.pw.resize(self.ents.len(), Vw::default());
        self.squeeze.sort_supports(&self.cons, cfg.gravity, self.ents.len());
        self.mark_weighed();
        self.last_cons.clear();
        let weighed = &self.weighed;
        self.last_cons.extend(self.cons.iter().filter(|c| {
            let (a, b) = (c.a as usize, c.b as usize);
            (c.ima == FP::ZERO && weighed[b]) || (c.imb == FP::ZERO && weighed[a])
        }));
        for sub in 0..subs {
            let h = FP::from_raw(base + i64::from((sub as i64) < rem));
            let g = cfg.gravity * h;
            for &i in &self.movers {
                let i = i as usize;
                if self.flags[i] & F_DYN != 0 {
                    self.vw[i].v += g;
                }
            }
            if !self.joints.is_empty() {
                crate::joints::begin_substep(&mut self.joints, &self.pw, h, integrate_rot);
            }
            let mut correcting = false;
            if !self.cons.is_empty() {
                correcting = solver::update_targets(&self.cons, &mut self.pool, &self.pw, cfg, h);
                solver::warm_start(&self.cons, &self.pool, &mut self.vw);
            }
            if self.joints.is_empty() {
                if !self.cons.is_empty() {
                    solver::solve(&mut self.cons, &mut self.pool, &mut self.vw, cfg.velocity_iterations);
                }
            } else {
                // Joints after contacts in every iteration.
                for it in 0..cfg.velocity_iterations {
                    solver::solve_range(&mut self.cons, &mut self.pool, &mut self.vw, it, 1);
                    crate::joints::solve(&mut self.joints, &mut self.vw);
                }
            }
            solver::solve(&mut self.last_cons, &mut self.pool, &mut self.vw, 1);
            for &i in &self.movers {
                let i = i as usize;
                let (v, w) = (self.vw[i].v, self.vw[i].w);
                let p = &mut self.pw[i];
                p.v += FPVec3::new(mul_round(v.x, h), mul_round(v.y, h), mul_round(v.z, h));
                p.w += FPVec3::new(mul_round(w.x, h), mul_round(w.y, h), mul_round(w.z, h));
            }
            if correcting {
                for it in 0..solver::RELAX_SWEEPS {
                    solver::relax(&self.cons, &mut self.pool, &mut self.vw, it);
                    crate::joints::solve(&mut self.joints, &mut self.vw);
                }
            }
            if !self.squeeze.order.is_empty() {
                solver::hold(&self.cons, &mut self.pool, &mut self.vw, &self.squeeze.order);
                crate::joints::solve(&mut self.joints, &mut self.vw);
            }
        }
        solver::restitute(&self.cons, &mut self.pool, &mut self.vw);
        solver::store_friction(&self.cons, &mut self.pool);
    }

    /// Builds current poses without changing the frame or the convex contacts'
    /// tick-start anchors. External rows are prepared against these positions.
    fn refresh_static_bodies(&mut self, bd: &[Body], cd: &[Collider]) {
        self.static_bodies.clear();
        self.current_binv.clear();
        self.current_binv.extend_from_slice(&self.binv);
        for &i in &self.movers {
            let i = i as usize;
            if self.flags[i] & F_DYN == 0 {
                continue;
            }
            let collider = cd[self.cslot[i] as usize];
            let mut body = bd[self.bslot[i] as usize];
            body.pos += self.pw[i].v;
            if self.pw[i].w != FPVec3::ZERO {
                body.rot = integrate_rot(body.rot, self.pw[i].w, FP::ONE);
            }
            body.vel = self.vw[i].v;
            body.omega = self.vw[i].w;
            self.current_binv[i].pos = body.pos;
            self.current_binv[i].inv_inertia = FPMat3::from_quat(body.rot).rotate_diag(body.inv_inertia);
            if !collider.is_sensor() {
                self.static_bodies.push(StaticContactBody { entity: self.ents[i], body, collider });
            }
        }
    }

    fn run_static_substeps<E>(
        &mut self,
        bd: &[Body],
        cd: &[Collider],
        old_cache: &[ContactCache],
        cfg: &PhysicsConfig,
        source: &mut StaticSource<'_, E>,
    ) -> Result<(), StaticContactError<E>> {
        let subs = cfg.substeps.max(1);
        let (base, rem) = (cfg.dt.raw() / i64::from(subs), cfg.dt.raw() % i64::from(subs));
        let convex_points = self.pool.len();
        self.pw.clear();
        self.pw.resize(self.ents.len(), Vw::default());
        self.static_support_lost.resize(self.ents.len(), false);
        self.static_slots.clear();
        self.static_slots.extend(self.ents.iter().map(|entity| source.objects.iter().any(|object| object.entity == *entity)));
        self.static_cache.clear();
        // A full tuple lookup below is deliberate: several independent
        // constraints can now belong to a single pair. Never carry a forward
        // cursor from a higher feature back to a lower feature of that pair.
        self.static_cache.extend_from_slice(old_cache);
        // A supported body may already have left the finite surface before
        // this tick's first refresh. Retain that incoming support observation
        // even though the provider correctly returns no current contact.
        for cached in old_cache {
            let a = self.ents.binary_search_by_key(&cached.a, |entity| entity.index);
            let b = self.ents.binary_search_by_key(&cached.b, |entity| entity.index);
            if let (Ok(a), Ok(b)) = (a, b) {
                if self.static_slots[a] && self.flags[b] & F_DYN != 0 {
                    self.static_support_lost[b] = true;
                }
                if self.static_slots[b] && self.flags[a] & F_DYN != 0 {
                    self.static_support_lost[a] = true;
                }
            }
        }
        self.start_vw.clone_from(&self.vw);
        self.mark_weighed();
        for sub in 0..subs {
            self.refresh_static_bodies(bd, cd);
            self.static_points.clear();
            (source.provider)(&self.static_bodies, cfg.contact_margin, &mut self.static_points)
                .map_err(StaticContactError::Provider)?;
            self.cons.retain(|constraint| !constraint.refreshed);
            self.pool.truncate(convex_points);
            self.append_static_constraints(cd, cfg, source.objects)?;
            // Accumulate across *all* refreshes. Looking only at the last
            // solved substep misses a surface left earlier in the same tick.
            for constraint in self.cons.iter().filter(|constraint| constraint.refreshed) {
                for i in [constraint.a as usize, constraint.b as usize] {
                    if self.flags[i] & F_DYN != 0 {
                        self.static_support_lost[i] = true;
                    }
                }
            }
            // Convex points are internally feature-sorted; external contacts
            // each have one point, independently oriented. Sorting all groups
            // keeps solving and the cache forward merge in pair/feature order.
            let pool = &self.pool;
            self.cons.sort_by_key(|constraint| (constraint.a, constraint.b, pool[constraint.first as usize].id));
            // only now are the external supports known
            if sub == 0 {
                self.yield_to_ground(bd, cfg);
                self.squeeze.find_hits(&mut self.cons, &self.pool, &self.start_vw, cfg);
            }
            let h = FP::from_raw(base + i64::from(i64::from(sub) < rem));
            let g = cfg.gravity * h;
            for &i in &self.movers {
                let i = i as usize;
                if self.flags[i] & F_DYN != 0 {
                    self.vw[i].v += g;
                }
            }
            let mut correcting = false;
            if !self.cons.is_empty() {
                correcting = crate::checked_solver::update_targets(&self.cons, &mut self.pool, &self.pw, cfg, h).map_err(|_| StaticContactError::NumericOverflow)?;
                crate::checked_solver::warm_start(&self.cons, &self.pool, &mut self.vw).map_err(|_| StaticContactError::NumericOverflow)?;
                crate::checked_solver::solve(&mut self.cons, &mut self.pool, &mut self.vw, cfg.velocity_iterations).map_err(|_| StaticContactError::NumericOverflow)?;
                self.last_cons.clear();
                let weighed = &self.weighed;
                self.last_cons.extend(self.cons.iter().filter(|c| c.refreshed && (weighed[c.a as usize] || weighed[c.b as usize])));
                crate::checked_solver::solve(&mut self.last_cons, &mut self.pool, &mut self.vw, 1).map_err(|_| StaticContactError::NumericOverflow)?;
            }
            // Optional geometry adapters may admit movement using this bound;
            // the convex-only path retains its original end-of-tick clamp.
            self.clamp_velocities(cfg);
            for _ in 0..DEPTH_SWEEPS {
                if !crate::checked_solver::limit_depth(&self.cons, &self.pool, &mut self.vw, &self.static_slots, h).map_err(|_| StaticContactError::NumericOverflow)? {
                    break;
                }
                self.clamp_velocities(cfg);
            }
            for &i in &self.movers {
                let i = i as usize;
                let (v, w) = (self.vw[i].v, self.vw[i].w);
                self.pw[i].v += FPVec3::new(mul_round(v.x, h), mul_round(v.y, h), mul_round(v.z, h));
                self.pw[i].w += FPVec3::new(mul_round(w.x, h), mul_round(w.y, h), mul_round(w.z, h));
            }
            if correcting {
                crate::checked_solver::relax(&self.cons, &mut self.pool, &mut self.vw).map_err(|_| StaticContactError::NumericOverflow)?;
                self.clamp_velocities(cfg);
            }
            self.squeeze.sort_supports(&self.cons, cfg.gravity, self.ents.len());
            if !self.squeeze.order.is_empty() {
                crate::checked_solver::hold(&self.cons, &mut self.pool, &mut self.vw, &self.squeeze.order).map_err(|_| StaticContactError::NumericOverflow)?;
                self.clamp_velocities(cfg);
            }
            crate::checked_solver::store_friction(&self.cons, &mut self.pool).map_err(|_| StaticContactError::NumericOverflow)?;
            self.static_cache.clear();
            for constraint in self.cons.iter().filter(|constraint| constraint.refreshed) {
                let point = &self.pool[constraint.first as usize];
                self.static_cache.push(ContactCache {
                    a: self.ents[constraint.a as usize].index,
                    b: self.ents[constraint.b as usize].index,
                    id: point.id,
                    // scratch copy only: the flag field carries `hit` over the refreshes of one tick
                    squeezed: u32::from(point.hit),
                    normal_impulse: point.jn,
                    tangent_impulse: point.jt,
                });
            }
        }
        crate::checked_solver::restitute(&self.cons, &mut self.pool, &mut self.vw).map_err(|_| StaticContactError::NumericOverflow)?;
        // the adapter admits only velocities within the limits, also right after a rebound
        self.clamp_velocities(cfg);
        // Retain the endpoint's actual feature ownership. A body can leave a
        // finite surface in any integration; its old contact must not survive
        // in the cache or let it fall asleep above a newly reached hole. Only
        // reacquired endpoint support clears the accumulated support-loss bit.
        self.refresh_static_bodies(bd, cd);
        self.static_points.clear();
        (source.provider)(&self.static_bodies, cfg.contact_margin, &mut self.static_points)
            .map_err(StaticContactError::Provider)?;
        self.cons.retain(|constraint| !constraint.refreshed);
        self.pool.truncate(convex_points);
        self.append_static_constraints(cd, cfg, source.objects)?;
        for constraint in self.cons.iter().filter(|constraint| constraint.refreshed) {
            self.static_support_lost[constraint.a as usize] = false;
            self.static_support_lost[constraint.b as usize] = false;
        }
        let pool = &self.pool;
        self.cons.sort_by_key(|constraint| (constraint.a, constraint.b, pool[constraint.first as usize].id));
        self.build_static_sleep_support(cfg)?;
        Ok(())
    }

    /// Drops for this tick the kinematic contacts that press a dynamic body into a depth-limited
    /// surface it touches: neither can give way, so they overlap instead.
    fn yield_to_ground(&mut self, bd: &[Body], cfg: &PhysicsConfig) {
        let kinematic = |i: u32| bd[self.bslot[i as usize] as usize].kind == BODY_KINEMATIC;
        // the dynamic side and the normal into it, for a contact with exactly one dynamic body
        let into = |c: &Constraint| {
            let a_dynamic = self.flags[c.a as usize] & F_DYN != 0;
            let b_dynamic = self.flags[c.b as usize] & F_DYN != 0;
            (a_dynamic != b_dynamic).then(|| if a_dynamic { (c.a, c.b, -c.normal) } else { (c.b, c.a, c.normal) })
        };
        self.ground.clear();
        for c in self.cons.iter().filter(|c| c.refreshed && c.max_depth != FP::MAX) {
            let Some((body, _, normal)) = into(c) else { continue };
            // a body that is leaving the surface is not pinned to it
            if self.pool[c.first as usize].sep <= cfg.linear_slop && self.vw[body as usize].v.dot(normal) <= cfg.sleep_linear_speed {
                self.ground.push((body, normal));
            }
        }
        if self.ground.is_empty() {
            return;
        }
        let ground = &self.ground;
        let opposed = |c: &Constraint| {
            into(c).is_some_and(|(body, other, normal)| {
                kinematic(other) && ground.iter().any(|&(b, up)| b == body && normal.dot(up) < -PRESS_ALIGNMENT)
            })
        };
        let mut cons = std::mem::take(&mut self.cons);
        cons.retain(|c| c.refreshed || !opposed(c));
        self.cons = cons;
    }

    /// Fills `weighed` from the islands of the contacts between dynamic bodies.
    fn mark_weighed(&mut self) {
        let n = self.ents.len();
        self.parent.clear();
        self.parent.extend(0..n as u32);
        for c in &self.cons {
            if self.binv[c.a as usize].inv_mass > FP::ZERO && self.binv[c.b as usize].inv_mass > FP::ZERO {
                let (ra, rb) = (find(&mut self.parent, c.a), find(&mut self.parent, c.b));
                self.parent[ra.max(rb) as usize] = ra.min(rb);
            }
        }
        self.island_inv_mass.clear();
        self.island_inv_mass.extend(self.binv.iter().map(|b| b.inv_mass));
        for i in 0..n {
            let root = find(&mut self.parent, i as u32) as usize;
            self.island_inv_mass[root] = self.island_inv_mass[root].min(self.binv[i].inv_mass);
        }
        self.weighed.clear();
        for i in 0..n {
            let root = find(&mut self.parent, i as u32) as usize;
            let inv = self.binv[i].inv_mass;
            self.weighed.push(inv > FP::ZERO && inv >= self.island_inv_mass[root] * HEAVY_RATIO);
        }
    }

    /// Under nonzero gravity, proximity alone cannot ground a body. Build
    /// dynamic islands only through endpoint contacts that are near enough to
    /// touch and transmitted a positive normal impulse. Refreshed geometry
    /// uses linear slop; ordinary convex rows retain their legacy contact skin.
    /// Anchor an island only when an immovable contact's normal pushes its dynamic side against
    /// gravity. Friction-only wall support stays awake conservatively.
    fn build_static_sleep_support<E>(&mut self, cfg: &PhysicsConfig) -> Result<(), StaticContactError<E>> {
        if cfg.gravity == FPVec3::ZERO || cfg.sleep_ticks == 0 {
            return Ok(());
        }
        let n = self.ents.len();
        self.static_sleep_supported.resize(n, false);
        self.parent.clear();
        self.parent.extend(0..n as u32);
        // First connect actual dynamic contacts, so anchors propagate through
        // a supported stack, but never through a far speculative neighbor.
        for k in 0..self.cons.len() {
            let c = self.cons[k];
            let (a, b) = (c.a as usize, c.b as usize);
            if self.flags[a] & F_DYN == 0 || self.flags[b] & F_DYN == 0
                || !self.has_endpoint_support(&c, cfg)? {
                continue;
            }
            let (ra, rb) = (find(&mut self.parent, c.a), find(&mut self.parent, c.b));
            if ra != rb {
                let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
                self.parent[hi as usize] = lo;
            }
        }
        for k in 0..self.cons.len() {
            let c = self.cons[k];
            let (a_dynamic, b_dynamic) = (self.flags[c.a as usize] & F_DYN != 0, self.flags[c.b as usize] & F_DYN != 0);
            if a_dynamic == b_dynamic || !self.has_endpoint_support(&c, cfg)? {
                continue;
            }
            if crate::checked_solver::supports_gravity(c.normal, cfg.gravity, b_dynamic)
                .map_err(|_| StaticContactError::NumericOverflow)? {
                let dynamic = if a_dynamic { c.a } else { c.b };
                let root = find(&mut self.parent, dynamic) as usize;
                self.static_sleep_supported[root] = true;
            }
        }
        // Union roots are the lowest member index, so this ascending expansion
        // preserves every root's support bit while filling its descendants.
        for i in 0..n {
            let root = find(&mut self.parent, i as u32) as usize;
            self.static_sleep_supported[i] = self.static_sleep_supported[root];
        }
        Ok(())
    }

    fn has_endpoint_support<E>(&self, constraint: &Constraint, cfg: &PhysicsConfig) -> Result<bool, StaticContactError<E>> {
        // Legacy convex rows stop approach inside their configured contact
        // skin. Such impulse-bearing contacts genuinely support that solver's
        // stacks. The expanded external query envelope has no such meaning:
        // refreshed terrain contacts must reach the smaller linear slop.
        for point in &self.pool[constraint.first as usize..(constraint.first + constraint.count) as usize] {
            // a convex row holds where it began, and box edge pairs can begin just beyond the margin
            let support_distance = if constraint.refreshed { cfg.linear_slop } else { cfg.contact_margin.max(point.sep) };
            if point.jn > FP::ZERO
                && crate::checked_solver::endpoint_separation(constraint, point, &self.pw)
                    .map_err(|_| StaticContactError::NumericOverflow)? <= support_distance {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn append_static_constraints<E>(
        &mut self,
        cd: &[Collider],
        cfg: &PhysicsConfig,
        objects: &[StaticContactObject],
    ) -> Result<(), StaticContactError<E>> {
        self.static_points.sort_by_key(|point| (
            point.body.index.min(point.static_body.index),
            point.body.index.max(point.static_body.index),
            point.feature_id,
        ));
        let mut previous = None;
        for point in &self.static_points {
            let body_index = self.ents.binary_search_by_key(&point.body.index, |entity| entity.index)
                .map_err(|_| StaticContactError::InvalidContact)?;
            let static_index = self.ents.binary_search_by_key(&point.static_body.index, |entity| entity.index)
                .map_err(|_| StaticContactError::InvalidContact)?;
            if self.ents[body_index] != point.body
                || self.ents[static_index] != point.static_body
                || self.flags[body_index] & (F_DYN | F_ACTIVE) != (F_DYN | F_ACTIVE)
                || !self.static_slots[static_index]
                || !valid_static_point(point)
            {
                return Err(StaticContactError::InvalidContact);
            }
            let (a, b, normal) = if body_index < static_index {
                (body_index, static_index, -point.normal)
            } else {
                (static_index, body_index, point.normal)
            };
            let key = (self.ents[a].index, self.ents[b].index, point.feature_id);
            if previous == Some(key) {
                return Err(StaticContactError::DuplicateFeature);
            }
            previous = Some(key);
            let object = objects.iter().find(|object| object.entity == point.static_body)
                .ok_or(StaticContactError::InvalidContact)?;
            let collider = &cd[self.cslot[body_index] as usize];
            if collider.layer & object.mask == 0 || object.layer & collider.mask == 0 {
                continue;
            }
            let mut contact = ContactPt {
                point: point.point,
                sep: point.separation,
                id: point.feature_id,
                ..ContactPt::default()
            };
            if let Ok(index) = self.static_cache.binary_search_by_key(&key, |cached| (cached.a, cached.b, cached.id)) {
                contact.jn = self.static_cache[index].normal_impulse;
                contact.jt = self.static_cache[index].tangent_impulse;
                contact.hit = self.static_cache[index].squeezed != 0;
            }
            let mut constraint = Constraint {
                a: a as u32,
                b: b as u32,
                count: 1,
                first: self.pool.len() as u32,
                normal,
                friction: mix_friction(collider.friction, object.friction),
                restitution: collider.restitution.max(object.restitution),
                refreshed: true,
                max_depth: point.max_depth,
                ..Constraint::default()
            };
            self.pool.push(contact);
            crate::checked_solver::prepare(core::slice::from_mut(&mut constraint), &mut self.pool, &self.current_binv, &self.vw, cfg).map_err(|_| StaticContactError::NumericOverflow)?;
            // restitution answers the speed at the surface, derived from the start of the tick
            // (sleep validation has no tick and no start velocities)
            if let (Some(p), Some(va), Some(vb), Some(pa), Some(pb)) =
                (self.pool.last_mut(), self.start_vw.get(a), self.start_vw.get(b), self.pw.get(a), self.pw.get(b))
            {
                let row = &p.rows[0];
                p.rest = crate::checked_solver::rel_vel(pa, pb, normal, row)
                    .and_then(|moved| {
                        let vn0 = crate::checked_solver::rel_vel(va, vb, normal, row)?;
                        crate::checked_solver::static_rest_speed(constraint.restitution, vn0, normal, point.separation, moved, b == body_index, cfg)
                    })
                    .map_err(|_| StaticContactError::NumericOverflow)?;
            }
            self.cons.push(constraint);
        }
        Ok(())
    }


    /// Keeps a badly over-constrained pile from producing runaway
    /// velocities.
    fn clamp_velocities(&mut self, cfg: &PhysicsConfig) {
        let (max_v, max_w) = (cfg.max_linear_speed, cfg.max_angular_speed);
        for &i in &self.movers {
            let i = i as usize;
            if self.flags[i] & F_DYN != 0 {
                let x = self.vw[i];
                self.vw[i] = Vw { v: clamp_vec(x.v, max_v), w: clamp_vec(x.w, max_w) };
            }
        }
    }

    /// Updates the sleep timers of the awake dynamic bodies and finds the
    /// islands (groups linked by contacts between dynamic bodies) in which
    /// every body has been still long enough to sleep.
    fn update_sleep(&mut self, bd: &[Body], cfg: &PhysicsConfig) {
        let enabled = cfg.sleep_ticks != 0;
        let limit = cfg.sleep_ticks.min(SLEEP_FLAG - 1);
        self.mtimer.clear();
        self.mslept.clear();
        let lin2 = cfg.sleep_linear_speed * cfg.sleep_linear_speed;
        let ang2 = cfg.sleep_angular_speed * cfg.sleep_angular_speed;
        let mut candidates = false;
        for &i in &self.movers {
            let i = i as usize;
            let mut t = 0;
            if enabled && self.flags[i] & F_DYN != 0 && !self.held.get(i).copied().unwrap_or(false) {
                let x = self.vw[i];
                let support_lost = self.static_support_lost.get(i).copied().unwrap_or(false);
                let supported = self.static_sleep_supported.get(i).copied().unwrap_or(true);
                let still = !support_lost && supported && x.v.length_sq() <= lin2 && x.w.length_sq() <= ang2;
                if still {
                    let prev = bd[self.bslot[i] as usize].sleep & !SLEEP_FLAG;
                    t = (prev + 1).min(limit);
                    candidates |= t >= limit;
                }
            }
            self.mtimer.push(t);
            self.mslept.push(0);
        }
        if !candidates {
            return;
        }
        let n = self.ents.len();
        self.parent.clear();
        self.parent.extend(0..n as u32);
        self.imin.clear();
        self.imin.resize(n, u32::MAX);
        // Union by lowest index, so a root is the lowest body of its island.
        for k in 0..self.cons.len() {
            let (a, b) = (self.cons[k].a as usize, self.cons[k].b as usize);
            if self.flags[a] & (F_DYN | F_ASLEEP) == F_DYN && self.flags[b] & (F_DYN | F_ASLEEP) == F_DYN {
                let (ra, rb) = (find(&mut self.parent, a as u32), find(&mut self.parent, b as u32));
                if ra != rb {
                    let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
                    self.parent[hi as usize] = lo;
                }
            }
        }
        for k in 0..self.movers.len() {
            let i = self.movers[k];
            if self.flags[i as usize] & F_DYN != 0 {
                let r = find(&mut self.parent, i) as usize;
                self.imin[r] = self.imin[r].min(self.mtimer[k]);
            }
        }
        for k in 0..self.movers.len() {
            let i = self.movers[k];
            if self.flags[i as usize] & F_DYN != 0 {
                let r = find(&mut self.parent, i) as usize;
                if self.imin[r] >= limit {
                    self.mslept[k] = self.ents[r].index + 1;
                }
            }
        }
    }

    /// Merges the contact cache of the pairs solved this tick with the old
    /// entries of pairs that were skipped because both bodies were idle
    /// (sleeping, static): their impulses stay for the wake-up.
    fn build_cache(&mut self, old_cache: &[ContactCache], any_asleep: bool) {
        self.new_cache.clear();
        self.carried.clear();
        if any_asleep {
            for c in old_cache {
                let sa = self.slot_of_index.get(c.a as usize).copied().unwrap_or(NONE);
                let sb = self.slot_of_index.get(c.b as usize).copied().unwrap_or(NONE);
                if sa != NONE && sb != NONE && (self.flags[sa as usize] | self.flags[sb as usize]) & F_ACTIVE == 0 {
                    self.carried.push(*c);
                }
            }
        }
        let mut ci = 0;
        for c in &self.cons {
            let (ea, eb) = (self.ents[c.a as usize].index, self.ents[c.b as usize].index);
            while ci < self.carried.len() && (self.carried[ci].a, self.carried[ci].b) < (ea, eb) {
                self.new_cache.push(self.carried[ci]);
                ci += 1;
            }
            for p in &self.pool[c.first as usize..(c.first + c.count) as usize] {
                self.new_cache.push(ContactCache { a: ea, b: eb, id: p.id, squeezed: u32::from(c.squeezed), normal_impulse: p.jn, tangent_impulse: p.jt });
            }
        }
        self.new_cache.extend_from_slice(&self.carried[ci..]);
    }
}

fn valid_static_point(point: &StaticContact) -> bool {
    let coordinate_limit = FP::from_int(60_000);
    let normal_limit = FP::from_int(2);
    for axis in 0..3 {
        let p = point.point.get(axis);
        let n = point.normal.get(axis);
        if p < -coordinate_limit || p > coordinate_limit || n < -normal_limit || n > normal_limit {
            return false;
        }
    }
    let norm_squared = point.normal.length_sq();
    point.separation >= -coordinate_limit
        && point.separation <= coordinate_limit
        && point.max_depth >= FP::ZERO
        && (norm_squared - FP::ONE).abs() <= FP::from_ratio(1, 100)
}

/// Same bits as `FPQuat::integrate_angular`, with the faster square root
/// and division of [`crate::fastmath`] (checked equal by a test).
pub(crate) fn integrate_rot(q: FPQuat, omega: FPVec3, dt: FP) -> FPQuat {
    let (wx, wy, wz) = (omega.x.raw() as i128, omega.y.raw() as i128, omega.z.raw() as i128);
    let (qx, qy, qz, qw) = (q.x.raw() as i128, q.y.raw() as i128, q.z.raw() as i128, q.w.raw() as i128);
    let h = dt.raw() as i128;
    let r = |v: i128| FP::from_raw(((v * h + (1 << 32)) >> 33) as i64);
    let x = q.x + r(wx * qw + wy * qz - wz * qy);
    let y = q.y + r(-wx * qz + wy * qw + wz * qx);
    let z = q.z + r(wx * qy - wy * qx + wz * qw);
    let w = q.w + r(-wx * qx - wy * qy - wz * qz);
    let len = sqrt(x * x + y * y + z * z + w * w);
    if len.raw() == 0 {
        FPQuat::IDENTITY
    } else {
        FPQuat::new(div(x, len), div(y, len), div(z, len), div(w, len))
    }
}

#[inline]
fn clamp_vec(v: FPVec3, m: FP) -> FPVec3 {
    FPVec3::new(v.x.clamp(-m, m), v.y.clamp(-m, m), v.z.clamp(-m, m))
}

fn find(parent: &mut [u32], mut x: u32) -> u32 {
    while parent[x as usize] != x {
        let p = parent[x as usize];
        parent[x as usize] = parent[p as usize];
        x = parent[x as usize];
    }
    x
}

/// Advances the physics state in `frame` by one fixed step. Panics if
/// [`crate::init`] was not called on this frame.
pub fn step(frame: &mut Frame, sc: &mut Scratch) {
    step_probed(frame, sc, &mut |_| {});
}

/// A phase of [`step`], reported to the probe of [`step_probed`] when the
/// phase ends. Broad and narrow phase repeat when a contact wakes a
/// sleeping island.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Body gather, ordering and wake rules.
    Gather,
    /// Transforms and bounding boxes.
    Transforms,
    /// Broad phase pair search.
    Broad,
    /// Contact manifolds and warm-start lookup.
    Narrow,
    /// Sensor overlaps, in a game that registered them.
    Sensors,
    /// Velocity integration.
    Integrate,
    /// Constraint setup and warm starting.
    Prepare,
    /// Sequential impulse iterations.
    Solve,
    /// Sleep timers and islands.
    Sleep,
    /// Position integration, write-back and cache store.
    Finish,
}

/// [`step`] that calls `probe` at the end of every [`Phase`]. The probe is
/// how benchmarks time phases without the sim crate touching a clock. It
/// must not affect the simulation.
pub fn step_probed(frame: &mut Frame, sc: &mut Scratch, probe: &mut impl FnMut(Phase)) {
    // The infallible convex-only route retains exactly its original pipeline.
    let result = step_impl::<core::convert::Infallible>(frame, sc, probe, None);
    debug_assert!(result.is_ok());
}

type StaticProvider<'a, E> = dyn FnMut(&[StaticContactBody], FP, &mut Vec<StaticContact>) -> Result<(), E> + 'a;

struct StaticSource<'a, E> {
    objects: &'a [StaticContactObject],
    provider: &'a mut StaticProvider<'a, E>,
}

pub(crate) fn step_static<E>(
    frame: &mut Frame,
    sc: &mut Scratch,
    objects: &[StaticContactObject],
    provider: &mut impl FnMut(&[StaticContactBody], FP, &mut Vec<StaticContact>) -> Result<(), E>,
) -> Result<(), StaticContactError<E>> {
    let mut source = StaticSource { objects, provider };
    step_impl(frame, sc, &mut |_| {}, Some(&mut source))
}

/// Read-only current-geometry validation, before any all-sleep fast path. A
/// separate scratch keeps discovery flags and callbacks out of runtime state.
pub(crate) fn validate_static_sleeping_support<E>(
    frame: &Frame,
    objects: &[StaticContactObject],
    provider: &mut impl FnMut(&[StaticContactBody], FP, &mut Vec<StaticContact>) -> Result<(), E>,
    hulls: Option<&Arc<HullSet>>,
) -> Result<(), StaticContactError<E>> {
    let state = frame.singleton::<PhysicsState>();
    let cfg = state.config;
    if objects.is_empty() || cfg.gravity == FPVec3::ZERO || cfg.sleep_ticks == 0 {
        return Ok(());
    }
    let (be, bd) = frame.dense::<Body>();
    if !bd.iter().any(|b| b.kind == BODY_DYNAMIC && b.sleep & SLEEP_FLAG != 0) {
        return Ok(());
    }
    let (ce, cd) = frame.dense::<Collider>();
    let (mut be, mut bd, mut ce, mut cd) = (be.to_vec(), bd.to_vec(), ce.to_vec(), cd.to_vec());
    for object in objects {
        if !frame.exists(object.entity) || frame.has::<Body>(object.entity) || frame.has::<Collider>(object.entity) {
            return Err(StaticContactError::InvalidStaticObject(object.entity));
        }
        be.push(object.entity);
        bd.push(Body::new_static(FPVec3::ZERO));
        ce.push(object.entity);
        cd.push(Collider::new(crate::Shape::sphere(FP::ZERO)).with_filter(0, 0));
    }
    let old_cache = frame.list(state.contacts);
    let mut validation = Scratch { hulls: hulls.cloned(), ..Scratch::new() };
    validation.gather(&be, &bd, &ce, &cfg);
    validation.wake_orphans(old_cache, &bd);
    let sleepers: Vec<Entity> = validation.ents.iter().zip(&validation.flags)
        .zip(&validation.cslot)
        // A sensor needs no support.
        .filter_map(|((&e, &f), &c)| (f & F_ASLEEP != 0 && !cd[c as usize].is_sensor()).then_some(e)).collect();
    if sleepers.is_empty() { return Ok(()); }
    // Enable only scratch discovery, never the authoritative bodies. Contacts
    // between two sleepers must be rebuilt to verify transitive support.
    for flag in &mut validation.flags {
        if *flag & F_DYN != 0 { *flag = (*flag & !F_ASLEEP) | F_ACTIVE; }
    }
    validation.rebuild_movers();
    validation.build_transforms(&bd, &cd, cfg.contact_margin);
    validation.broad_phase();
    validation.narrow_phase(&cd, old_cache, cfg.contact_margin);
    validation.integrate_velocities(&bd, &cfg);
    // Preflight reports exact current velocities, not damped/integrated ones.
    for i in 0..validation.ents.len() {
        let body = bd[validation.bslot[i] as usize];
        validation.vw[i] = Vw { v: body.vel, w: body.omega };
    }
    validation.pw.resize(validation.ents.len(), Vw::default());
    crate::checked_solver::prepare(&mut validation.cons, &mut validation.pool,
        &validation.binv, &validation.vw, &cfg).map_err(|_| StaticContactError::NumericOverflow)?;
    validation.static_slots.extend(validation.ents.iter().map(|e| objects.iter().any(|object| object.entity == *e)));
    validation.static_cache.extend_from_slice(old_cache);
    validation.refresh_static_bodies(&bd, &cd);
    provider(&validation.static_bodies, cfg.contact_margin, &mut validation.static_points)
        .map_err(StaticContactError::Provider)?;
    validation.append_static_constraints(&cd, &cfg, objects)?;
    validation.build_static_sleep_support(&cfg)?;
    for sleeper in sleepers {
        let i = validation.ents.binary_search_by_key(&sleeper.index, |e| e.index)
            .map_err(|_| StaticContactError::UnsupportedSleepingSupport(sleeper))?;
        if !validation.static_sleep_supported.get(i).copied().unwrap_or(false) {
            return Err(StaticContactError::UnsupportedSleepingSupport(sleeper));
        }
    }
    Ok(())
}

fn step_impl<E>(
    frame: &mut Frame,
    sc: &mut Scratch,
    probe: &mut impl FnMut(Phase),
    mut source: Option<&mut StaticSource<'_, E>>,
) -> Result<(), StaticContactError<E>> {
    let st = *frame.singleton::<PhysicsState>();
    let cfg = st.config;
    assert!(cfg.dt.raw() > 0, "orr_physics3d: call orr_physics3d::init before step");
    crate::joints::settle(frame);
    sc.triggers.clear();
    let sensing = sensors::registered(frame);

    // Read phase: everything is computed from shared borrows of the frame.
    let idle = 'read: {
        let (be, bd) = frame.dense::<Body>();
        let (ce, cd) = frame.dense::<Collider>();
        // External geometry has real frame identity but no fabricated convex
        // collider component. Temporary zero-mask entries only give the shared
        // solver a massless slot and keep orphan/sleep/cache entity handling.
        let mut extended_bodies = Vec::new();
        let mut extended_colliders = Vec::new();
        let mut extended_be = Vec::new();
        let mut extended_ce = Vec::new();
        let (be, bd, ce, cd) = if let Some(source) = source.as_ref() {
            extended_be.extend_from_slice(be);
            extended_bodies.extend_from_slice(bd);
            extended_ce.extend_from_slice(ce);
            extended_colliders.extend_from_slice(cd);
            for object in source.objects {
                extended_be.push(object.entity);
                extended_bodies.push(Body::new_static(FPVec3::ZERO));
                extended_ce.push(object.entity);
                extended_colliders.push(Collider::new(crate::Shape::sphere(FP::ZERO)).with_filter(0, 0));
            }
            (&extended_be[..], &extended_bodies[..], &extended_ce[..], &extended_colliders[..])
        } else {
            (be, bd, ce, cd)
        };
        let old_cache = frame.list(st.contacts);
        let old_overlaps = sensors::overlaps(frame);

        sc.gather(be, bd, ce, &cfg);
        if sc.flags.iter().any(|&f| f & F_ASLEEP != 0) {
            sc.wake_orphans(old_cache, bd);
        }
        probe(Phase::Gather);
        if sc.movers.is_empty() {
            // Nothing moves: no contacts to solve, no state to change. The
            // cache of the sleeping pairs stays as it is.
            sc.cons.clear();
            sc.pool.clear();
            sc.pairs.clear();
            sc.mslept.clear();
            sc.asleep_end = sc.flags.iter().filter(|&&f| f & F_ASLEEP != 0).count() as u32;
            // Game code may still have placed, moved or removed something.
            if sensing && (!old_overlaps.is_empty() || cd.iter().any(Collider::is_sensor)) {
                sc.build_transforms(bd, cd, cfg.contact_margin);
                sc.broad_phase();
                sc.sense(cd, old_overlaps);
            } else {
                sc.new_overlaps.clear();
            }
            break 'read true;
        }
        sc.build_transforms(bd, cd, cfg.contact_margin);
        probe(Phase::Transforms);

        // Solid contacts (warm-started from last tick's cache). A contact
        // between a moving body and a sleeping one wakes the sleeper's
        // island, and then the contacts are rebuilt with the island awake.
        let mut rounds = 0;
        loop {
            // The wake flags may have changed the sweep flags.
            for (b, &f) in sc.sorted.iter_mut().zip(&sc.flags) {
                b.set_body_flags(f);
            }
            sc.broad_phase();
            probe(Phase::Broad);
            sc.narrow_phase(cd, old_cache, cfg.contact_margin);
            probe(Phase::Narrow);
            if sc.wake_touching(bd) && rounds < MAX_WAKE_ROUNDS {
                rounds += 1;
                continue;
            }
            break;
        }
        if sensing {
            sc.sense(cd, old_overlaps);
            probe(Phase::Sensors);
        }

        // Dynamics.
        sc.integrate_velocities(bd, &cfg);
        probe(Phase::Integrate);
        if source.is_some() {
            crate::checked_solver::prepare(&mut sc.cons, &mut sc.pool, &sc.binv, &sc.vw, &cfg)
                .map_err(|_| StaticContactError::NumericOverflow)?;
        } else {
            solver::prepare(&mut sc.cons, &mut sc.pool, &sc.binv, &sc.vw, &cfg);
        }
        sc.joints = crate::joints::prepare(frame, &sc.ents, &sc.bslot, bd, &sc.binv, &mut sc.held);
        if source.is_none() {
            sc.squeeze.find_hits(&mut sc.cons, &sc.pool, &sc.vw, &cfg);
        }
        probe(Phase::Prepare);
        if let Some(source) = source.as_mut() {
            sc.run_static_substeps(bd, cd, old_cache, &cfg, source)?;
        } else {
            sc.run_substeps(&cfg);
        }
        sc.clamp_velocities(&cfg);
        probe(Phase::Solve);
        sc.update_sleep(bd, &cfg);
        probe(Phase::Sleep);

        let asleep_now = sc.flags.iter().filter(|&&f| f & F_ASLEEP != 0).count() as u32;
        sc.build_cache(old_cache, asleep_now > 0);
        sc.asleep_end = asleep_now + sc.mslept.iter().filter(|&&x| x != 0).count() as u32;
        false
    };
    if sensing {
        sensors::store(frame, &sc.new_overlaps);
    }
    if idle {
        probe(Phase::Finish);
        return Ok(());
    }

    // Position integration and write-back, for the bodies that moved.
    let limit = cfg.sleep_ticks.min(SLEEP_FLAG - 1);
    for k in 0..sc.movers.len() {
        let i = sc.movers[k] as usize;
        let dynamic = sc.flags[i] & F_DYN != 0;
        let Some(b) = frame.get_mut::<Body>(sc.ents[i]) else { continue };
        if sc.mslept[k] != 0 {
            // Refreshed contacts were prepared at the last substep pose. Keep
            // that pose even on the tick that enters sleep, so a later wake's
            // cached normal remains at most one admitted substep out of date.
            // The historical convex-only sleep/write-back path is unchanged.
            if source.is_some() {
                b.pos += sc.pw[i].v;
                if sc.pw[i].w != FPVec3::ZERO {
                    b.rot = integrate_rot(b.rot, sc.pw[i].w, FP::ONE);
                }
            }
            b.sleep = SLEEP_FLAG | limit;
            b.island = sc.mslept[k];
            b.vel = FPVec3::ZERO;
            b.omega = FPVec3::ZERO;
            continue;
        }
        let (v, w) = (sc.vw[i].v, sc.vw[i].w);
        b.pos += sc.pw[i].v;
        if sc.pw[i].w != FPVec3::ZERO {
            b.rot = integrate_rot(b.rot, sc.pw[i].w, FP::ONE);
        }
        b.vel = v;
        b.omega = w;
        if dynamic {
            b.sleep = sc.mtimer[k];
            b.island = 0;
        }
    }

    // Persist the warm-starting cache (sorted by (a, b, id)).
    store_list(frame, st.contacts, &sc.new_cache);
    probe(Phase::Finish);
    Ok(())
}

/// Replaces the contents of a frame list, in place when the length is
/// unchanged.
pub(crate) fn store_list<T: Component>(frame: &mut Frame, h: FrameList<T>, new: &[T]) {
    if frame.list(h).len() == new.len() {
        frame.list_mut(h).copy_from_slice(new);
    } else {
        frame.list_clear(h);
        for v in new {
            frame.list_push(h, *v);
        }
    }
}
