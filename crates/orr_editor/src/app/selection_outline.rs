//! Collider surface wires for the editor only; no simulation or picking authority.
use orr_render::RenderList3D;
use orr_sample::wire::segments;
use orr_view::RenderItem3;
#[cfg(test)]
use orr_sample::wire::MAX_SEGMENTS;
#[cfg(test)]
use orr_view::Shape3;

/// Append a complete valid outline, or leave the list unchanged.
pub(super) fn append(list: &mut RenderList3D, item: &RenderItem3) {
    if let Some(segments) = segments(item) {
        for (a, b) in segments {
            list.line(a, b, 2.0, [1.0, 0.85, 0.2, 1.0]);
        }
    }
}

#[cfg(test)]
#[path = "selection_outline/tests.rs"]
mod tests;
