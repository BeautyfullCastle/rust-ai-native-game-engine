//! Capsule, box and hull contacts against the heightfield.
//!
//! A straight part of a body can only reach into the terrain between its own
//! corners over a ridge or a rim, so corners plus those edges cover it.

use orr_fp::{FPMat3, FPVec3, FP};
use orr_physics3d::{
    Body, HullSet, PhysicsConfig, Shape, SHAPE_BOX, SHAPE_CAPSULE, SHAPE_SPHERE,
};

use crate::asset::TerrainView;
use crate::geometry::{
    cell_triangles, coordinate_ok, cross, normal_distance, raw, sphere_contacts, sub, vertex,
    GeometryError, TerrainContact,
};
use crate::ridges::edges;
use crate::step::{MAX_SPHERE_CANDIDATES, MAX_SPHERE_CONTACTS};

const CORNER_ID: u32 = 0xc000_0000;
/// Marks the contacts of the second end sphere of a capsule.
const SECOND_END: u32 = 1 << 28;
/// Marks the contacts of the inner sphere of a fast body.
const CENTER: u32 = 1 << 27;

/// Inner radius (guards the center) and outer radius of a supported hull.
pub(crate) fn hull_profile(shape: &Shape, hulls: Option<&HullSet>) -> Option<(FP, FP)> {
    let hull = hulls?.get(shape.hull)?;
    let mut inner = FP::MAX;
    for i in 0..hull.face_count() {
        let (normal, indices) = hull.face(i)?;
        inner = inner.min(normal.dot(hull.vertices()[usize::from(*indices.first()?)]));
    }
    let limit = FP::from_int(14);
    let mut outer = FP::ZERO;
    for &v in hull.vertices() {
        if [v.x, v.y, v.z].iter().any(|c| c.abs() > limit) {
            return None;
        }
        outer = outer.max(v.length());
    }
    let inner_ok = (FP::from_ratio(1, 4)..=FP::from_int(8)).contains(&inner);
    (inner_ok && outer <= limit).then_some((inner, outer))
}

/// Whether corners and edges alone could let the terrain reach the center within a substep.
pub(crate) fn outruns(vel: FPVec3, inner: FP, cfg: &PhysicsConfig) -> bool {
    let h = cfg.dt / FP::from_int(cfg.substeps.max(1) as i32);
    (vel.x.abs() + vel.y.abs() + vel.z.abs()) * h > inner / 4
}

/// Inner radius (guards the center, bounds the depth) and outer radius of a shape.
pub(crate) fn radii(shape: &Shape, hulls: Option<&HullSet>) -> Result<(FP, FP), GeometryError> {
    Ok(match shape.kind {
        SHAPE_SPHERE => (shape.radius, shape.radius),
        SHAPE_BOX => {
            let h = shape.half;
            (h.x.min(h.y).min(h.z), h.length())
        }
        SHAPE_CAPSULE => (shape.radius, shape.half.y + shape.radius),
        _ => hull_profile(shape, hulls).ok_or(GeometryError("unsupported hull"))?,
    })
}

/// Speculative margin that covers a substep of travel, or why none can.
pub(crate) fn query_margin(margin: FP, displacement: FP) -> Result<FP, GeometryError> {
    let margin = margin.max(displacement);
    if margin > FP::from_int(2) {
        return Err(GeometryError(
            "substep displacement exceeds the 2 unit contact query margin; lower speed or increase substeps",
        ));
    }
    Ok(margin)
}

/// Upper bound of how far a point `reach` from the center moves in a substep.
fn travel(cfg: &PhysicsConfig, reach: FP) -> Result<FP, GeometryError> {
    let substeps = i128::from(cfg.substeps.max(1));
    let h = (i128::from(cfg.dt.raw()) + substeps - 1) / substeps;
    // 7/4 is above sqrt(3): the speed limits are per axis.
    let spin = (i128::from(cfg.max_angular_speed.raw()) * i128::from(reach.raw())) >> 16;
    let speed = i128::from(cfg.max_linear_speed.raw()) + spin;
    let raw = (7 * speed * h) / (4 << 16) + 3;
    i64::try_from(raw)
        .map(FP::from_raw)
        .map_err(|_| GeometryError("substep displacement overflow"))
}

/// The guard of the sphere path for a sphere inside the body.
fn guard(
    view: &TerrainView<'_>,
    center: FPVec3,
    radius: FP,
    margin: FP,
) -> Result<Vec<TerrainContact>, GeometryError> {
    let contacts = sphere_contacts(view, center, radius, margin, MAX_SPHERE_CANDIDATES)?;
    if contacts
        .iter()
        .any(|p| p.separation < -(radius / 2) + FP::from_raw(8))
    {
        return Err(GeometryError("body begins or ends too deeply inside terrain"));
    }
    Ok(contacts)
}

/// Contacts of a dynamic capsule, box or hull, ordered by feature id.
pub(crate) fn convex_contacts(
    view: &TerrainView<'_>,
    body: &Body,
    shape: &Shape,
    cfg: &PhysicsConfig,
    hulls: Option<&HullSet>,
    displacement: FP,
    margin: FP,
) -> Result<Vec<TerrainContact>, GeometryError> {
    let (inner, outer) = radii(shape, hulls)?;
    if !coordinate_ok(body.pos) {
        return Err(GeometryError("geometry coordinate limit"));
    }
    let margin = query_margin(margin, displacement.max(travel(cfg, outer)?))?;
    let turn = FPMat3::from_quat(body.rot);
    let mut out = Vec::new();
    // the inner sphere lies inside the body, so its contacts are true ones; rest never needs them
    let fast = outruns(body.vel, inner, cfg);
    for mut contact in guard(view, body.pos, inner, if fast { margin } else { FP::ZERO })? {
        if fast || contact.separation < -(inner / 8) {
            contact.feature_id |= CENTER;
            out.push(contact);
        }
    }
    if shape.kind == SHAPE_CAPSULE {
        let axis = turn.col(1) * shape.half.y;
        for (bit, end) in [(0, body.pos - axis), (SECOND_END, body.pos + axis)] {
            for mut contact in guard(view, end, shape.radius, margin)? {
                contact.feature_id |= bit;
                out.push(contact);
            }
        }
    } else {
        let above = surface_above(view, body.pos)?;
        let mut corner = |index: usize, local: FPVec3| -> Result<(), GeometryError> {
            let p = body.pos + turn.mul_vec(local);
            let Some((a, up)) = triangle_under(view, p)? else {
                return Ok(());
            };
            // Two-sided like the sphere path: the center decides the side.
            let normal = match above {
                Some(false) => -up,
                Some(true) => up,
                None if (body.pos - a).dot(up) < FP::ZERO => -up,
                None => up,
            };
            let separation = (p - a).dot(normal);
            if separation <= margin && separation >= -inner {
                out.push(TerrainContact {
                    point: p - normal * (separation * FP::HALF),
                    normal,
                    separation,
                    feature_id: CORNER_ID | index as u32,
                });
            }
            Ok(())
        };
        if shape.kind == SHAPE_BOX {
            let h = shape.half;
            for i in 0..8 {
                let side = |bit: usize, v: FP| if i >> bit & 1 == 1 { v } else { -v };
                corner(i, FPVec3::new(side(0, h.x), side(1, h.y), side(2, h.z)))?;
            }
        } else if let Some(hull) = hulls.and_then(|set| set.get(shape.hull)) {
            for (i, &v) in hull.vertices().iter().enumerate() {
                corner(i, v)?;
            }
        }
    }
    edges(view, body, shape, hulls, outer, margin, &mut out)?;
    if out.len() > MAX_SPHERE_CONTACTS {
        return Err(GeometryError("terrain contact budget"));
    }
    out.sort_unstable_by_key(|c| c.feature_id);
    Ok(out)
}

/// Vertex `a` and the upward unit normal of the triangle below or above `p`.
fn triangle_under(
    view: &TerrainView<'_>,
    p: FPVec3,
) -> Result<Option<(FPVec3, FPVec3)>, GeometryError> {
    let asset = view.asset;
    let spacing = asset.spacing.raw();
    let cell = |v: FP, origin: FP, count: u32| {
        let delta = v.raw() - origin.raw();
        if delta < 0 || delta > i64::from(count - 1) * spacing {
            return None;
        }
        let i = (delta / spacing).min(i64::from(count - 2));
        Some((i as u32, delta - i * spacing))
    };
    let (Some((x, fx)), Some((z, fz))) = (
        cell(p.x, asset.origin[0], asset.width),
        cell(p.z, asset.origin[1], asset.depth),
    ) else {
        return Ok(None);
    };
    let Some(triangles) = cell_triangles(view, x, z) else {
        return Ok(None);
    };
    let ids = triangles[usize::from(fz < fx)];
    let a = vertex(view, ids[0])?;
    let ab = sub(raw(vertex(view, ids[1])?), raw(a))?;
    let ac = sub(raw(vertex(view, ids[2])?), raw(a))?;
    let wide = cross(ab, ac)?;
    Ok(Some((a, normal_distance(wide, wide)?.0)))
}

/// Whether `p` is above the surface at its X/Z, or `None` with no surface there.
fn surface_above(view: &TerrainView<'_>, p: FPVec3) -> Result<Option<bool>, GeometryError> {
    Ok(triangle_under(view, p)?.map(|(a, up)| (p - a).dot(up) >= FP::ZERO))
}
