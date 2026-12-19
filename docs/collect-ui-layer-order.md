# Collect HUD layer ordering

Re-implemented on 2026-12-19 from the archived `archive/su/hud-layer-order-20261012`
(commit `7925088`), which was not merged into `main` (#563 §5). Only the editor
panel change and its CPU tests were carried over. The archived hosted GPU/export
gate and its workflow were not.

## User workflow

Select a node in the optional Collect UI document panel (`collect-ui` feature).

- **Bring subtree to front** puts the node and all of its descendants after the
  other nodes of the same screen.
- **Send subtree to back** puts a root node before the other nodes of its screen,
  or a child node right after its parent.

Collect UI draws nodes in flat document order (later is on top; see
`crates/orr_sample/src/authored_ui.rs`), and a parent must come before its
children. The subtree keeps its internal order, including interleaved
descendants. IDs, parents, geometry, text, screen, action, binding and the
schema do not change. Nodes outside the subtree keep their relative order. A move
that does not change the order within the node's screen is a no-op and adds no
history.

## History

- Undo entries keep the selected node by stable ID, so Undo and **Redo UI edit**
  restore both the order and the selection after a reorder.
- History is bounded at 32 entries in each direction.
- A no-op or rejected edit keeps Redo. A new accepted edit clears it.
- Add, Remove and Duplicate change the selection only after the candidate
  document is accepted, so a rejected edit leaves the selection unchanged.
- Save and reopen use the existing font check, directory pin, external-edit
  check and atomic save.
- During Play the controls are disabled, like the other panel controls.

## Tests

`cargo test --release -p orr_editor --features collect-ui --lib collect_ui_panel`
runs the 10 tests in `crates/orr_editor/src/collect_ui_layer_order_tests.rs` with
the existing panel tests. They cover the pure reorder, other screens, no-op and
rejected edits, bounded history, the real panel widgets (egui_kittest) through
select, reorder, Undo, Redo, Save and reopen, a runtime `CollectUi` pointer click
that reaches the new topmost button, and the read-only fence during Play.

Not covered: running the actual `EditorApp` with a GPU, exported-game pixels and
native window input.
