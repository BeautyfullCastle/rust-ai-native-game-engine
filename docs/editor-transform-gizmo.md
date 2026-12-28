# Transform handles in the 3D viewport

With one entity selected in Edit mode, the 3D viewport of `orr_editor` draws handles at its position. They keep the same size on screen and are drawn over the scene.

## Keys

| Key | Toolbar button | Handles |
|---|---|---|
| Q | No handles | none |
| W | Move tool (default) | three axis arrows, three plane squares |
| E | Rotate tool | three rings |
| R | Scale tool | three axis boxes, one centre box for uniform scale |

The keys do nothing in Play mode, with a modifier held, while a dialog is open, or while a text field or another widget has keyboard focus.

Hold Ctrl (Command) while dragging to snap: move in steps of 0.5 units, rotation in steps of 15 degrees, the scale factor in steps of 0.1. Snapping is relative to the value at the start of the drag.

## Contract

- A drag edits the same fields as the Inspector, shows the result while the button is down, and is one undo step.
- Escape, window focus loss, or losing the selected entity rolls the drag back. A drag that ends where it started leaves no undo step.
- A handle under the pointer wins over picking and terrain sculpting. A tool that already owns the pointer (placement, endpoint and patrol picks) hides the handles.
- Values are stored as fixed point. Fields that the drag does not touch keep their exact value.

## Fields

| Entity | Move | Rotate | Scale |
|---|---|---|---|
| Has `orr_physics3d::Body` | `Body.pos` | `Body.rot` | `Collider.shape`; no collider, no scale |
| Otherwise, has `orr_gfx::Transform3` | `position` | `rotation` | `scale` |
| Otherwise, is a joint with both bodies | `Joint.anchor_a`, `Joint.anchor_b` | no | no |

## Joint anchors

Select an `orr_physics3d::Joint` in the Hierarchy and use the Move tool. A disc marks the anchor on the first body and a square the one on the second.

- Drag a disc or square to move that anchor across the picture; its distance from the camera stays. The arrows and plane squares move it along the world axes. They stay on the anchor pressed last; a click on the other one brings them there.
- Anchors within 0.01 units of each other, such as the pivot of a hinge, show one disc and move together. To take them apart, type one of them in the Inspector.
- The bodies stay where they are. The `length` of a rod, rope or spring follows if it was within 0.01 of the distance between the anchors when the drag began, so the joint still fits in Play. Any other length stays: a rope with slack keeps its slack and a stretched spring its rest length. The anchor handles of the 2D viewport do the same.
- Moving a body does not change `length`.
- Also works in a game connected with `--connect`. The limits and motor of the joint are edited in the Inspector.

## Limits

- Move handles follow the world axes. Scale handles follow the entity's own axes.
- Body rings turn around world axes. `Transform3` rings are the pitch, yaw and roll axes, so each ring changes exactly one angle. They are not the world axes once the entity is rotated.
- A box collider scales per axis. A sphere or capsule scales uniformly only. Scaling a collider keeps the mass; inertia that matched the shape is updated in the same undo step ([mass](editor-yard3d-authoring.md#mass)).
- A `Transform3` on an entity with a body is ignored, as it is by the engine.
- An axis that points at the camera, and a plane seen edge-on, have no handle. Orbit the camera to reach them.
- No 2D viewport handles and no multi-selection.
