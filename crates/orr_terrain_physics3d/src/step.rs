//! Atomic bounded terrain runtime adapter.
//!
//! No center crossing: for largest substep h and per-axis clamp V, each displacement has L1
//! length at most D = ceil(3 V h) + 3 raw units, and contacts are gathered within at least D.
//! Before integration the solver removes approach speed that would end a substep deeper than
//! 3/8 of the inner radius along any contact normal. The distance to a triangle is convex, so a
//! sphere center stays at least 5/8 of its radius away from every triangle it could reach. A fast
//! capsule, box or hull gets the same bound from the contacts of its inner sphere.
//! Every tick also requires r/2 at both ends; a state that fails is refused atomically.
//! This is not swept CCD and does not promise the exact time of first contact.

use crate::asset::{terrain_view, TerrainView};
use crate::convex::{convex_contacts, hull_profile, outruns, query_margin, radii};
use crate::geometry::{sphere_contacts, GeometryError};
use orr_ecs::{Entity, Frame};
use orr_fp::{fp, FPQuat, FPVec3, FP};
use orr_physics3d::{
    Body, Collider, ContactCache, PhysicsConfig, PhysicsState, Scratch, StaticContact,
    StaticContactBody, StaticContactObject, BODY_DYNAMIC, BODY_KINEMATIC, BODY_STATIC, SHAPE_BOX,
    SHAPE_CAPSULE, SHAPE_HULL, SHAPE_SPHERE, HullSet, Shape, MAX_HULL_COORDINATE,
};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// Maximum ordinary physics bodies admitted by the terrain runtime profile.
pub const MAX_TERRAIN_BODIES: u32 = 512;
// 512 bodies with 64 terrain points and 6 neighbours of 4 points each stay below this
const MAX_CACHED_CONTACTS: usize = 65536;
/// Smallest inverse mass of a dynamic body: 65 raw units, a mass of about 1008.
pub const MIN_TERRAIN_INV_MASS: FP = FP::from_raw(65);
// 512 bodies of mass 1008 each changing speed by 560 in one substep press 2.9e8, below 2^29.
const MAX_NORMAL_IMPULSE: FP = FP::from_raw((1 << 29) << 16);
// friction is at most 2 and a world axis mixes both tangents, so below 2^31
const MAX_TANGENT_IMPULSE: FP = FP::from_raw((1 << 31) << 16);
/// Largest admitted linear speed cap, per axis. At 60 Hz and 8 substeps a substep then
/// displaces about 1 unit, within the 2 unit contact query margin.
pub const MAX_TERRAIN_LINEAR_SPEED: FP = FP::from_raw(160 << 16);
/// Maximum triangles visited for a sphere on one provider refresh.
pub const MAX_SPHERE_CANDIDATES: u32 = 4096;
/// Maximum contacts retained per sphere on one refresh.
pub const MAX_SPHERE_CONTACTS: usize = 64;
/// An unsupported, malformed, or unsafe frame/configuration. Frame is unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerrainStepError(pub String);
impl fmt::Display for TerrainStepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for TerrainStepError {}
fn bad(message: &str) -> TerrainStepError {
    TerrainStepError(message.to_owned())
}
fn vec_in(v: FPVec3, lo: FP, hi: FP) -> bool {
    [v.x, v.y, v.z].into_iter().all(|x| (lo..=hi).contains(&x))
}
fn positive(v: FP, max: FP) -> bool {
    v >= FP::ZERO && v <= max
}

/// A useful supported default: 60 Hz, eight substeps, per-axis linear speed
/// at most 16. The cap may be raised to [`MAX_TERRAIN_LINEAR_SPEED`].
pub fn terrain_config() -> PhysicsConfig {
    PhysicsConfig {
        max_linear_speed: fp!(16),
        max_angular_speed: fp!(16),
        ..PhysicsConfig::default()
    }
}
fn validate_config(c: &PhysicsConfig) -> Result<FP, TerrainStepError> {
    if c.dt <= FP::ZERO
        || c.dt > FP::from_ratio(1, 30)
        || !(1..=64).contains(&c.substeps)
        || c.dt.raw() < c.substeps as i64
        || !(1..=16).contains(&c.velocity_iterations)
        || !positive(c.baumgarte, FP::ONE)
        || !positive(c.linear_slop, fp!(0.0625))
        || !positive(c.contact_margin, fp!(0.25))
        || !positive(c.restitution_threshold, fp!(128))
        || !positive(c.max_correction_speed, fp!(16))
        || c.max_linear_speed <= FP::ZERO
        || c.max_linear_speed > MAX_TERRAIN_LINEAR_SPEED
        || !positive(c.max_angular_speed, fp!(64))
        || !vec_in(c.gravity, fp!(-128), fp!(128))
        || !positive(c.sleep_linear_speed, fp!(1))
        || !positive(c.sleep_angular_speed, fp!(1))
        || c.sleep_ticks > 65535
        || c._pad != 0
    {
        return Err(bad("unsupported terrain physics configuration"));
    }
    let h = (c.dt.raw() + c.substeps as i64 - 1) / c.substeps as i64;
    let d = ((3i128 * c.max_linear_speed.raw() as i128 * h as i128 + 65535) / 65536) + 3;
    Ok(FP::from_raw(
        i64::try_from(d).map_err(|_| bad("substep displacement overflow"))?,
    ))
}
fn validate_body(b: &Body, c: &Collider, cfg: &PhysicsConfig) -> Result<(), TerrainStepError> {
    if !vec_in(b.pos, fp!(-1024), fp!(1024))
        || !vec_in(b.vel, -cfg.max_linear_speed, cfg.max_linear_speed)
        || !vec_in(b.omega, -cfg.max_angular_speed, cfg.max_angular_speed)
        || !vec_in(b.inv_inertia, FP::ZERO, fp!(1024))
        || !positive(b.inv_mass, fp!(64))
        || (b.kind == BODY_DYNAMIC && b.inv_mass < MIN_TERRAIN_INV_MASS)
        || !positive(b.linear_damping, fp!(64))
        || !positive(b.angular_damping, fp!(64))
        || ![BODY_STATIC, BODY_DYNAMIC, BODY_KINEMATIC].contains(&b.kind)
        || b._pad != 0
    {
        return Err(bad("body outside bounded terrain runtime profile"));
    }
    let q = b.rot;
    // a normalized quaternion can round to just past one
    let limit = FP::ONE + FP::from_raw(256);
    if ![q.x, q.y, q.z, q.w]
        .into_iter()
        .all(|v| (-limit..=limit).contains(&v))
    {
        return Err(bad("invalid body orientation"));
    }
    let norm = [q.x, q.y, q.z, q.w]
        .into_iter()
        .map(|v| (v.raw() as i128) * (v.raw() as i128))
        .sum::<i128>();
    if (norm - (1i128 << 32)).abs() > (1 << 24) {
        return Err(bad("body quaternion must be normalized"));
    }
    if !positive(c.restitution, FP::ONE)
        || !positive(c.friction, fp!(2))
        || c.flags != 0
        || c._pad != 0
        || (c.shape.hull != 0 && c.shape.kind != SHAPE_HULL)
    {
        return Err(bad("unsupported collider material or flags"));
    }
    let s = c.shape;
    // only dynamic bodies touch the terrain; the others get the sizes of ordinary physics
    let (small, large, hull) = if b.kind == BODY_DYNAMIC {
        (fp!(0.25), fp!(8), fp!(14))
    } else {
        (fp!(0.05), fp!(1000), MAX_HULL_COORDINATE)
    };
    let radius_ok = (small..=large).contains(&s.radius);
    let shape_ok = match s.kind {
        SHAPE_SPHERE => radius_ok && s.half == FPVec3::ZERO,
        SHAPE_BOX => s.radius == FP::ZERO && vec_in(s.half, small, large),
        SHAPE_CAPSULE => {
            radius_ok
                && s.half.x == FP::ZERO
                && s.half.z == FP::ZERO
                && positive(s.half.y, large)
                && s.half.y + s.radius <= large
        }
        SHAPE_HULL => s.radius == FP::ZERO && vec_in(s.half, FP::ZERO, hull),
        _ => false,
    };
    if !shape_ok {
        return Err(bad("unsupported collider shape dimensions"));
    }
    Ok(())
}
fn permits(view: &TerrainView<'_>, collider: &Collider) -> bool {
    view.collider.layer & collider.mask != 0 && collider.layer & view.collider.mask != 0
}
fn check_sphere(
    view: &TerrainView<'_>,
    b: &Body,
    c: &Collider,
    displacement: FP,
    margin: FP,
) -> Result<Vec<crate::TerrainContact>, GeometryError> {
    let contacts = sphere_contacts(
        view,
        b.pos,
        c.shape.radius,
        query_margin(margin, displacement)?,
        MAX_SPHERE_CANDIDATES,
    )?;
    if contacts.len() > MAX_SPHERE_CONTACTS {
        return Err(GeometryError("sphere contact budget"));
    }
    // Closest-point rounding is <= two raw distance units; an eight-unit
    // guard keeps the geometric r/2 argument conservative at Q16 boundaries.
    if contacts
        .iter()
        .any(|p| p.separation < -(c.shape.radius / 2) + FP::from_raw(8))
    {
        return Err(GeometryError(
            "sphere begins or ends too deeply inside terrain",
        ));
    }
    Ok(contacts)
}

/// Terrain contacts of one permitted dynamic body, or why it cannot be on terrain.
fn check_body(
    view: &TerrainView<'_>,
    b: &Body,
    c: &Collider,
    cfg: &PhysicsConfig,
    hulls: Option<&HullSet>,
    displacement: FP,
    margin: FP,
) -> Result<Vec<crate::TerrainContact>, GeometryError> {
    match c.shape.kind {
        SHAPE_SPHERE => check_sphere(view, b, c, displacement, margin),
        SHAPE_HULL if hull_profile(&c.shape, hulls).is_none() => Err(GeometryError(
            "terrain hull is missing from the hull set or outside its size limits",
        )),
        _ => convex_contacts(view, b, &c.shape, cfg, hulls, displacement, margin),
    }
}

/// The last contacts of each body within one call. Validation, the first substep and the
/// endpoint ask for the same pose again, and a resting body keeps one pose all tick.
#[derive(Default)]
struct Memo(BTreeMap<Entity, Posed>);

struct Posed {
    /// Everything `check_body` reads that can change within one call.
    key: (FPVec3, FPQuat, Shape, FP, bool),
    contacts: Vec<crate::TerrainContact>,
}

impl Memo {
    #[allow(clippy::too_many_arguments)]
    fn contacts(
        &mut self,
        entity: Entity,
        view: &TerrainView<'_>,
        b: &Body,
        c: &Collider,
        cfg: &PhysicsConfig,
        hulls: Option<&HullSet>,
        displacement: FP,
        margin: FP,
    ) -> Result<&[crate::TerrainContact], GeometryError> {
        let fast = radii(&c.shape, hulls).is_ok_and(|(inner, _)| outruns(b.vel, inner, cfg));
        let key = (b.pos, b.rot, c.shape, margin, fast);
        let hit = self.0.get(&entity).is_some_and(|p| p.key == key);
        if !hit {
            let contacts = check_body(view, b, c, cfg, hulls, displacement, margin)?;
            self.0.insert(entity, Posed { key, contacts });
        }
        Ok(self.0.get(&entity).map_or(&[], |p| &p.contacts))
    }
}

fn validate_physics_registration(frame: &Frame) -> Result<(), TerrainStepError> {
    if frame.registry().singleton_id::<PhysicsState>().is_none()
        || frame.registry().component_id::<Body>().is_none()
        || frame.registry().component_id::<Collider>().is_none()
        || frame.registry().list_id::<ContactCache>().is_none()
    {
        return Err(bad("physics types are not registered"));
    }
    Ok(())
}

/// Validates present terrain physics without changing frame state. Empty
/// optional terrain uses the original physics numerical contract. A dynamic body
/// whose filters permit terrain is checked against it, even far away or asleep.
/// Static and kinematic bodies never touch the terrain. Hulls need
/// [`validate_frame_with_hulls`].
pub fn validate_frame(frame: &Frame) -> Result<(), TerrainStepError> {
    validate_frame_with_hulls(frame, None)
}

/// [`validate_frame`] with the hull set that the frame's hull shapes index.
pub fn validate_frame_with_hulls(
    frame: &Frame,
    hulls: Option<&Arc<HullSet>>,
) -> Result<(), TerrainStepError> {
    validate(frame, hulls, &mut Memo::default())
}

fn validate(
    frame: &Frame,
    hulls: Option<&Arc<HullSet>>,
    memo: &mut Memo,
) -> Result<(), TerrainStepError> {
    validate_physics_registration(frame)?;
    let view = terrain_view(frame).map_err(|e| bad(&e.to_string()))?;
    if view.is_none() {
        return Ok(());
    }
    let state = frame.singleton::<PhysicsState>();
    let cfg = state.config;
    let displacement = validate_config(&cfg)?;
    let cache = frame.list(state.contacts);
    if !frame.list_is_alive(state.contacts) || cache.len() > MAX_CACHED_CONTACTS {
        return Err(bad("invalid physics contact cache"));
    }
    if view.as_ref().is_some_and(|v| v.collider.friction > fp!(2)) {
        return Err(bad("terrain friction exceeds bounded runtime profile"));
    }
    let (entities, bodies) = frame.dense::<Body>();
    if entities.len() > MAX_TERRAIN_BODIES as usize
        || frame.dense::<Collider>().0.len() != entities.len()
    {
        return Err(bad("terrain body count or unmatched collider"));
    }
    for (&e, b) in entities.iter().zip(bodies) {
        let c = frame
            .get::<Collider>(e)
            .ok_or_else(|| bad("body without collider"))?;
        validate_body(b, c, &cfg)?;
        if let Some(view) = &view {
            let fixed_hull = b.kind != BODY_DYNAMIC && c.shape.kind == SHAPE_HULL;
            if fixed_hull && permits(view, c) && hulls.is_none_or(|h| h.get(c.shape.hull).is_none()) {
                return Err(bad("hull is missing from the hull set"));
            }
            if b.kind == BODY_DYNAMIC && permits(view, c) {
                let set = hulls.map(|h| h.as_ref());
                let contacts = memo
                    .contacts(e, view, b, c, &cfg, set, displacement, cfg.contact_margin)
                    .map_err(|e| bad(&e.to_string()))?;
                // the cache is searched last: most bodies are awake or touching
                if b.sleep & orr_physics3d::SLEEP_FLAG != 0
                    && contacts.is_empty()
                    && cache.iter().any(|p| {
                        p.normal_impulse > FP::ZERO
                            && ((p.a == e.index && p.b == view.asset.entity.index)
                                || (p.b == e.index && p.a == view.asset.entity.index))
                    })
                {
                    return Err(bad(
                        "sleeping body has stale terrain support; wake after teleporting",
                    ));
                }
            }
        }
    }
    let mut previous = None;
    for c in cache {
        let key = (c.a, c.b, c.id);
        if c.a >= c.b || previous.is_some_and(|p| p >= key) {
            return Err(bad("invalid cached contact ordering"));
        }
        previous = Some(key);
        if !positive(c.normal_impulse, MAX_NORMAL_IMPULSE)
            || !vec_in(c.tangent_impulse, -MAX_TANGENT_IMPULSE, MAX_TANGENT_IMPULSE)
            || c.squeezed > 1
        {
            return Err(bad("unsafe cached contact impulse"));
        }
    }
    let view = view.as_ref().expect("present terrain checked above");
    let objects = [StaticContactObject {
        entity: view.asset.entity,
        friction: view.collider.friction,
        restitution: view.collider.restitution,
        layer: view.collider.layer,
        mask: view.collider.mask,
    }];
    let set = hulls.map(|h| h.as_ref());
    orr_physics3d::validate_static_sleeping_support_with_hulls(
        frame,
        &objects,
        &mut |bodies, margin, out| {
            provide(view, displacement, &cfg, set, memo, bodies, margin, out)
        },
        hulls,
    )
    .map_err(|e| bad(&format!("terrain sleeping support: {e:?}")))?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn provide(
    view: &TerrainView<'_>,
    displacement: FP,
    cfg: &PhysicsConfig,
    hulls: Option<&HullSet>,
    memo: &mut Memo,
    bodies: &[StaticContactBody],
    margin: FP,
    out: &mut Vec<StaticContact>,
) -> Result<(), GeometryError> {
    for b in bodies {
        validate_body(&b.body, &b.collider, cfg)
            .map_err(|_| GeometryError("substep body outside runtime profile"))?;
        if !permits(view, &b.collider) {
            continue;
        }
        let max_depth = radii(&b.collider.shape, hulls)?.0 * 3 / 8;
        let found = memo.contacts(
            b.entity,
            view,
            &b.body,
            &b.collider,
            cfg,
            hulls,
            displacement,
            margin,
        )?;
        for p in found {
            out.push(StaticContact {
                body: b.entity,
                static_body: view.asset.entity,
                point: p.point,
                normal: p.normal,
                separation: p.separation,
                feature_id: p.feature_id,
                max_depth,
            });
        }
    }
    Ok(())
}

/// Advances bounded physics with actual terrain contacts refreshed every
/// substep and after final integration. Any failure leaves the Frame unchanged.
/// Runtime geometry is read solely from a Frame snapshot; no host asset or
/// pointer-keyed cache participates. Scratch may safely be reused after errors.
/// With no admitted terrain, this invokes the original ordinary physics step
/// unchanged, with its original numerical contract rather than this profile.
pub fn terrain_step(frame: &mut Frame, scratch: &mut Scratch) -> Result<(), TerrainStepError> {
    validate_physics_registration(frame)?;
    if terrain_view(frame)
        .map_err(|e| bad(&e.to_string()))?
        .is_none()
    {
        let state = frame.singleton::<PhysicsState>();
        if state.config.dt.raw() <= 0
            || state.config.dt.raw() < i64::from(state.config.substeps.max(1))
        {
            return Err(bad("invalid ordinary physics timestep"));
        }
        if !frame.list_is_alive(state.contacts) {
            return Err(bad("invalid physics contact cache"));
        }
        orr_physics3d::step(frame, scratch);
        return Ok(());
    }
    let hulls = scratch.hull_set();
    let mut memo = Memo::default();
    validate(frame, hulls.as_ref(), &mut memo)?;
    let source = frame.clone();
    let cfg = source.singleton::<PhysicsState>().config;
    let displacement = validate_config(&cfg)?;
    let view = terrain_view(&source)
        .map_err(|e| bad(&e.to_string()))?
        .ok_or_else(|| bad("terrain disappeared from snapshot"))?;
    let objects = [StaticContactObject {
        entity: view.asset.entity,
        friction: view.collider.friction,
        restitution: view.collider.restitution,
        layer: view.collider.layer,
        mask: view.collider.mask,
    }];
    let result = orr_physics3d::step_with_static_contacts(
        frame,
        scratch,
        &objects,
        &mut |bodies, margin, out| {
            let set = hulls.as_deref();
            provide(&view, displacement, &cfg, set, &mut memo, bodies, margin, out)
        },
    );
    result.map_err(|e| bad(&format!("terrain physics step: {e:?}")))?;
    // Validate the newly produced cache as well. Keep rejection atomic even if
    // another ordinary collider made a solver impulse exceed the profile.
    if let Err(e) = validate(frame, hulls.as_ref(), &mut memo) {
        frame.copy_from(&source);
        return Err(e);
    }
    Ok(())
}

/// Returns the admitted terrain entity, for diagnostics.
pub fn terrain_entity(frame: &Frame) -> Result<Option<Entity>, TerrainStepError> {
    Ok(terrain_view(frame)
        .map_err(|e| bad(&e.to_string()))?
        .map(|v| v.asset.entity))
}
