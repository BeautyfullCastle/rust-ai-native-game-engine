//! Contacts of the grid edges a body can reach between its own corners.

use orr_fp::{FPMat3, FPVec3, FP};
use orr_physics3d::{segment_contacts, Body, HullSet, Shape, SHAPE_BOX, SHAPE_CAPSULE};

use crate::asset::TerrainView;
use crate::geometry::{
    cell_triangles, cross, dot, raw, sub, vertex, GeometryError, TerrainContact,
};
use crate::step::MAX_SPHERE_CANDIDATES;

const EDGE_ID: u32 = 0x6000_0000;

/// Adds the contacts of the convex ridges and the rims near the body.
pub(crate) fn edges(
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
    // the narrow phase only answers within `margin`, so an edge outside this box cannot touch;
    // the slack covers rounding and a quaternion that is not quite normalized
    let turn = FPMat3::from_quat(body.rot);
    let half = match shape.kind {
        SHAPE_BOX => FPVec3::new(
            turn.r0.abs().dot(shape.half),
            turn.r1.abs().dot(shape.half),
            turn.r2.abs().dot(shape.half),
        ),
        SHAPE_CAPSULE => {
            FPVec3::new(turn.r0.y.abs(), turn.r1.y.abs(), turn.r2.y.abs()) * shape.half.y
                + FPVec3::splat(shape.radius)
        }
        _ => FPVec3::splat(outer),
    };
    let grown = half + FPVec3::splat(margin + outer / 32 + FP::from_ratio(1, 64));
    let (low, high) = (body.pos - grown, body.pos + grown);
    // The triangle `which` of a cell, if it exists, without its hole.
    let triangle = |x: Option<u32>, z: Option<u32>, which: usize| {
        Some(cell_triangles(view, x?, z?)?[which])
    };
    // the budget above keeps counting the whole reach, only the walk is narrowed
    let narrow = |from: u32, to: u32, lo: FP, hi: FP, origin: FP| {
        let cell = |v: FP| (i128::from(v.raw()) - i128::from(origin.raw())).div_euclid(spacing);
        let clamp = |v: i128| v.clamp(i128::from(from), i128::from(to)) as u32;
        (clamp(cell(lo) - 1), clamp(cell(hi)))
    };
    let (walk_x0, walk_x1) = narrow(x0, x1 + 1, low.x, high.x, asset.origin[0]);
    let (walk_z0, walk_z1) = narrow(z0, z1 + 1, low.z, high.z, asset.origin[1]);
    for z in walk_z0..=walk_z1 {
        for x in walk_x0..=walk_x1 {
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
                let (a, b) = (vertex(view, i)?, vertex(view, end)?);
                if (0..3).any(|k| a.get(k).max(b.get(k)) < low.get(k) || a.get(k).min(b.get(k)) > high.get(k)) {
                    continue;
                }
                let mut faces = triangles.into_iter().flatten();
                let Some(first) = faces.next() else {
                    continue;
                };
                let second = faces.next();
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
