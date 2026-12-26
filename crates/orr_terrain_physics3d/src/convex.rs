//! Capsule, box and hull contacts against the heightfield.
//!
//! A straight part of a body can only reach into the terrain between its own
//! corners over a ridge or a rim, so corners plus those edges cover it.

use orr_fp::{FPMat3, FPVec3, FP};
use orr_physics3d::{
    segment_contacts, Body, HullSet, PhysicsConfig, Shape, SHAPE_BOX, SHAPE_CAPSULE,
};

use crate::asset::TerrainView;
use crate::geometry::{
    cell_triangles, coordinate_ok, cross, dot, normal_distance, raw, sphere_contacts, sub, vertex,
    GeometryError, TerrainContact,
};
use crate::step::{MAX_SPHERE_CANDIDATES, MAX_SPHERE_CONTACTS};

const CORNER_ID: u32 = 0xc000_0000;
const EDGE_ID: u32 = 0x6000_0000;
/// Marks the contacts of the second end sphere of a capsule.
const SECOND_END: u32 = 1 << 28;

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
    let (inner, outer) = match shape.kind {
        SHAPE_BOX => {
            let h = shape.half;
            (h.x.min(h.y).min(h.z), h.length())
        }
        SHAPE_CAPSULE => (shape.radius, shape.half.y + shape.radius),
        _ => hull_profile(shape, hulls).ok_or(GeometryError("unsupported hull"))?,
    };
    if !coordinate_ok(body.pos) {
        return Err(GeometryError("geometry coordinate limit"));
    }
    if displacement > inner / 4 {
        return Err(GeometryError(
            "substep displacement exceeds inner radius / 4; lower speed or increase substeps",
        ));
    }
    let margin = margin.max(displacement).max(travel(cfg, outer)?);
    let turn = FPMat3::from_quat(body.rot);
    let mut out = Vec::new();
    if shape.kind == SHAPE_CAPSULE {
        if travel(cfg, shape.half.y)? > inner / 4 {
            return Err(GeometryError(
                "capsule end displacement exceeds radius / 4; lower speed or increase substeps",
            ));
        }
        guard(view, body.pos, inner, FP::ZERO)?;
        let axis = turn.col(1) * shape.half.y;
        for (bit, end) in [(0, body.pos - axis), (SECOND_END, body.pos + axis)] {
            for mut contact in guard(view, end, shape.radius, margin)? {
                contact.feature_id |= bit;
                out.push(contact);
            }
        }
    } else {
        guard(view, body.pos, inner, FP::ZERO)?;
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

/// Adds the contacts of the convex ridges and the rims near the body.
fn edges(
    view: &TerrainView<'_>,
    body: &Body,
    shape: &Shape,
    hulls: Option<&HullSet>,
    outer: FP,
    margin: FP,
    out: &mut Vec<TerrainContact>,
) -> Result<(), GeometryError> {
    let asset = view.asset;
    let (w, d) = (asset.width, asset.depth);
    let spacing = i128::from(asset.spacing.raw());
    let reach = i128::from(outer.raw()) + i128::from(margin.raw());
    let range = |v: FP, origin: FP, count: u32| {
        let delta = i128::from(v.raw()) - i128::from(origin.raw());
        let max = i128::from(count - 1) * spacing;
        (delta + reach >= 0 && delta - reach <= max).then(|| {
            let index = |v: i128| v.div_euclid(spacing).clamp(0, i128::from(count - 2)) as u32;
            (index(delta - reach), index(delta + reach))
        })
    };
    let (Some((x0, x1)), Some((z0, z1))) = (
        range(body.pos.x, asset.origin[0], w),
        range(body.pos.z, asset.origin[1], d),
    ) else {
        return Ok(());
    };
    if u64::from(x1 - x0 + 1) * u64::from(z1 - z0 + 1) * 2 > u64::from(MAX_SPHERE_CANDIDATES) {
        return Err(GeometryError("terrain candidate budget"));
    }
    // The triangle `which` of a cell, if it exists, without its hole.
    let triangle = |x: Option<u32>, z: Option<u32>, which: usize| {
        Some(cell_triangles(view, x?, z?)?[which])
    };
    for z in z0..=z1 + 1 {
        for x in x0..=x1 + 1 {
            let i = z * w + x;
            let (in_x, in_z) = (x <= x1, z <= z1);
            // Each grid edge with its two triangles: along X, along Z, diagonal.
            let grid = [
                (in_x, i + 1, [
                    triangle(Some(x), Some(z), 1),
                    triangle(Some(x), z.checked_sub(1), 0),
                ]),
                (in_z, i + w, [
                    triangle(Some(x), Some(z), 0),
                    triangle(x.checked_sub(1), Some(z), 1),
                ]),
                (in_x && in_z, i + w + 1, [
                    triangle(Some(x), Some(z), 0),
                    triangle(Some(x), Some(z), 1),
                ]),
            ];
            for (inside, end, triangles) in grid {
                if !inside {
                    continue;
                }
                let mut faces = triangles.into_iter().flatten();
                let Some(first) = faces.next() else {
                    continue;
                };
                let second = faces.next();
                let (a, b) = (vertex(view, i)?, vertex(view, end)?);
                let near = outer + margin;
                if a.y.max(b.y) < body.pos.y - near || a.y.min(b.y) > body.pos.y + near {
                    continue;
                }
                let far = |t: [u32; 3]| t.into_iter().find(|&v| v != i && v != end).unwrap_or(t[0]);
                let tip = vertex(view, far(first))?;
                let up = {
                    let p = vertex(view, first[0])?;
                    let ab = sub(raw(vertex(view, first[1])?), raw(p))?;
                    cross(ab, sub(raw(vertex(view, first[2])?), raw(p))?)?
                };
                let other = match second {
                    Some(t) => Some(vertex(view, far(t))?),
                    None => None,
                };
                // Flat and hollow edges are covered by the corners and ends.
                if let Some(v) = other {
                    if dot(up, sub(raw(v), raw(a))?)? >= 0 {
                        continue;
                    }
                }
                let found = segment_contacts(shape, body.pos, body.rot, hulls, (a, b), margin);
                if found.count == 0 {
                    continue;
                }
                let along = (b - a).normalize_or_zero();
                // The normal must point away from every face at this edge.
                let outward = |tip: FPVec3| {
                    let inward = tip - a;
                    let inward = (inward - along * inward.dot(along)).normalize_or_zero();
                    found.normal.dot(inward) <= FP::from_ratio(1, 128)
                };
                if !outward(tip) || !other.is_none_or(outward) {
                    continue;
                }
                let key = EDGE_ID | (i.min(end) << 13) | i.max(end);
                for (k, p) in found.points[..found.count as usize].iter().enumerate() {
                    out.push(TerrainContact {
                        point: p.point,
                        normal: found.normal,
                        separation: p.separation,
                        feature_id: key | ((k as u32) << 26),
                    });
                }
            }
        }
    }
    Ok(())
}
