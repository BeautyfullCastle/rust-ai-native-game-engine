//! Contacts of the grid edges a body can reach between its own corners.

use orr_fp::{FPVec3, FP};
use orr_physics3d::{segment_contacts, Body, HullSet, Shape};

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
