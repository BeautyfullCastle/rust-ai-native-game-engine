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

/// Lines the marks of a proposal may take of the instances one frame can draw.
const MARK_LINES: usize = 16_384;

/// Append a proposal's marks: the outline of each shape and, for a moved one, the way it took.
pub(super) fn append_marks(list: &mut RenderList3D, marks: &[crate::editor::Mark3d]) {
    let lines = marks.iter().flat_map(|mark| segments(&mark.item).into_iter().flatten().chain(mark.way).map(|line| (line, mark.color)));
    for ((a, b), color) in lines.take(MARK_LINES) {
        list.line(a, b, 2.0, color);
    }
}

#[cfg(test)]
#[path = "selection_outline/tests.rs"]
mod tests;
