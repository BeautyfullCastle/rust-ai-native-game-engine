# Yard3D scene authoring and host-timeline skeletal playback

This is the main editor viewport backed by the existing Yard3D ERP host and
`RemoteBridge<Yard3D>`. It is not the separate Arena animation-preview pane.
The editor never owns a second simulation/document.

## Open and edit

```sh
cargo run --release -p orr_editor --features models -- \
  --game yard3d --scene scenes/yard3d_authoring.scene.yaml
```

Without `models`, Yard3D procedural rendering, picking, reflected inspection,
scene editing and the host timeline still work. Model import/package dependencies
remain optional. `animated-models` adds host-timeline skeletal playback in the
main Yard3D viewport and preserves the older independent Arena preview pane.

The supplied fixture contains ground and two dynamic boxes. Rain is disabled and
the body limit is 128. `+ 3D Box` creates a dynamic box through `world.spawn` and
selects its persistent GUID. Hierarchy and viewport selections share one selected
entity. Picking finds the nearest oriented collider bounding proxy; it is not
mesh-accurate picking, and sphere/capsule proxies are conservative boxes.

### Add a body

`+ Shape` (Yard3D, ViewYard3D, HullYard and TerrainYard3D) adds one of these as one
undo step and selects it. In TerrainYard3D the one-click button is `+ Terrain Sphere`.

| Entry | Collider | Body |
|---|---|---|
| Box | half extents 0.5 | dynamic, mass and inertia at density 1 |
| Sphere | radius 0.5 | the same |
| Capsule | half length 0.5, radius 0.5 | the same |
| Floor (static) | half extents 4, 0.25, 4 | static |
| Wall (static) | half extents 2, 1, 0.25 | static |

#### Where a new body goes

The one-click button and the menu use the same rule.

1. The ray through the middle of the 3D view picks the point: the first terrain or
   collider it meets (sensors and terrain holes do not count), else the plane y = 0
   (not in TerrainYard3D), within 200 m.
2. The new body stands on that surface. On a collider it goes on top of it, moved
   inward so that it stays over the top. On terrain it stands on the highest point
   under it, and it is kept inside the terrain.
3. If nothing is met (the sky), a dynamic body starts at the camera's focus point and
   a floor or wall stands on the ground below it.
4. If another body is in that place, a dynamic body goes up, above it. A floor or wall
   goes along +X, past it.
5. Positions are multiples of 0.05 and stay within 1000 m of the origin.

Bodies added one after another without moving the camera make a stack. Taken places
are judged by the upright boxes around the colliders.

`+ Light` uses the same point. The light hangs 4 m above that surface, or halfway to
a ceiling that is nearer than 8 m; seeing nothing, it is at the camera's focus point.
If another light is within 0.5 m, it goes 1 m along +X. A Room takes one point light.

### Mass

A dynamic body has a `mass` field under its `orr_physics3d::Body` fields (Edit mode).
It writes `inv_mass`. Inertia "matches" when it is that of a uniform solid of the
collider's shape at that mass; an axis set to 0 (locked) is left out.

- A shape change in the Inspector or with the Scale tool keeps the mass. If the inertia
  matched before the change, `inv_inertia` is updated in the same undo step. Otherwise
  it is left as written.
- A mass change updates `inv_inertia` on the same condition.
- When the inertia does not match, the Inspector says so and `Fix inertia` sets it.
  A body without mass or with rotation locked has a button for that as well.
- Static and kinematic bodies are not changed. Edits during Play are not followed.
- HullYard sets mass and inertia from the shape at density 1 on every shape change
  ([hull colliders](physics3d-convex-hull.md)); the editor leaves that to the scene.
- `orr` and other remote clients are not affected: `world.patch` changes only what it names.

Right-drag orbits, middle-drag pans, the wheel zooms. Open **Exact 3D transform**
to enter decimal XYZ and the entire unit quaternion (x/y/z/w); **Apply XYZ +
rotation** sends one host transaction. A rejected quaternion rolls back the
position as well. Existing reflected fields remain available. Scene undo/redo
uses the host's document history. Vec2 selection nudge and 2D batch movement are
not offered for Yard3D.

## Assign a verified static model

Install a package into a project using the existing package manager. For example,
with a scene copied into a disposable project directory:

```sh
mkdir -p /tmp/yard-project
cp scenes/yard3d_authoring.scene.yaml /tmp/yard-project/yard.scene.yaml
cargo run --release -p orr_package --bin orr_pkg -- install /tmp/yard-project \
  --path assets/imported_scene_demo
```

Open the copied scene in that project.
In **Static model binding**, set **Project** to the project directory relative
to the scene directory (`.` when the scene is at the project root), then choose
**Create model bindings**. Set **Package** to `sample-imported-scene` and **Asset**
to `foreground.glb` or `background.glb`. Select a box and click **Assign static
model**. The assigned mesh replaces that body's decorative proxy in the main
viewport; its collider and physics are unchanged. Selection still highlights the
collider proxy.

Local model offset, positive scale, and unit quaternion are presentation-only.
The final model placement is body pose × local offset/rotation/scale × imported
node transform. Body position/rotation are read from the latest host snapshot;
no displayed float is written back to physics. Imported and procedural geometry
share one single-sample color/depth target, so nearer opaque geometry occludes
farther geometry regardless of batch order.

Only declared, verified installed package files are accepted. Package digest,
source hash, path containment and model validation are checked before assignment.
Changed content is diagnosed rather than silently changing a saved binding.
An invalid replacement or explicit reload retains the last valid document/cache.
**Reload verified models** explicitly checks installed content again.

## Assign skeletal content and use the host timeline

Build with `--features animated-models` and install `assets/animation_demo`
with the same package command. The package is `sample-animation`, asset
`animated.glb`; it contains the independent `bend` (index 0) and `pulse`
(index 1) clips. Choose the animated kind, clip index and Once/Loop policy,
then assign to a persistent body GUID. Static and animated assets can coexist
in the same Yard project and sidecar. Yard's loader permits only compiled
model/animation capabilities; the Arena preview retains its narrower policy.

Animation uses exactly the immutable host snapshot that supplied the Body
transforms: absolute `tick / tick_rate` at fixed 1x. Host speed already changes
tick progression and is not applied again. Rolling history does not move the
animation origin. Paused repeated frames therefore use identical poses;
Step, backward Seek and restart sample directly from the requested tick.
Edit and Stop use rest pose, while paused Play at tick 0 and Seek 0 use the
selected clip's time-zero pose. Once holds its endpoint and Loop wraps.
Invalid clock/range/pose input rejects the frame before changing visible output.

For a skinned asset the external placement is Body pose × local TRS. The
sampled hierarchy is applied once by the existing skinning renderer; the
mesh-node transform is not applied a second time. Instances sharing one
immutable asset use one renderer/batch but have independent owned sampled poses.
Procedural, static and skinned batches share one depth attachment and clear.
They also cast into one shared directional shadow map and receive from that
same map. Yard keeps its existing afternoon sun, center `[0, 0, 0]` and radius
36; the imported-scene coordinator uses a fixed 1024×1024 depth map. Animated
casters use the same owned sampled pose as their visible mesh. A hidden bound
collider proxy is absent from both passes; selection/debug lines do not cast.
The complete mixed CPU frame is preflighted before target resizing or GPU cache
changes, including bounded finite shadow center/radius validation. Rejected
frames preserve the last valid native texture. Model bytes, shadow resources
and floating-point poses remain outside authoritative ECS.

## Persistence, playback and boundaries

- The sidecar is `<scene path>.models.json`, written as schema version 2 with
  explicit `static` or `animated` kinds, package/path/digest/source-hash identity,
  local TRS and persistent scene GUIDs. Animated bindings also persist a clip
  index and `once`/`loop` policy. Version-1 static sidecars remain readable and
  migrate on save. Recyclable ECS handles, GPU handles and elapsed playback
  time are never persisted
- **Save model bindings**, **Undo model**, and **Redo model** affect only the
  sidecar. The ordinary scene Save/Undo/Redo affect only the host scene. Save
  both; a successful scene save does not mean the sidecar was saved
- Existing sidecars are loaded on local scene open. A failed sidecar open does
  not replace the current valid binding state. Dirty sidecars block replacement
  until saved or explicitly discarded
- At most 256 bound entities and eight distinct verified model assets are
  presented. Orphan GUID bindings do not attach to a new entity reusing an old
  handle
- Model binding edits are disabled during Play. Play/Pause/Step/Seek/Stop are the
  actual Yard3D host timeline. The bound mesh follows authoritative physics;
  Stop restores authored poses. This is not a controlled 3D character game
- A remote host's scene path never authorizes local package or sidecar access
- Proposal preview is currently not rendered in 3D; the viewport explicitly
  displays the live host snapshot and labels that limitation

The composed path is bounded opaque diffuse, single-sample, with shared
directional shadows. It does not claim full glTF PBR, imported-mesh colliders,
transparent/alpha-tested shadows, cascades, point-light shadows,
root motion, a character controller, IK, retargeting, an animation graph,
prefab/export or scene/sidecar atomic project save. Standalone
model/skinned renderers still reject `Lighting.shadows = true`; shared shadows
require the composed coordinator. Native-window, physical-GPU and
Windows-local acceptance remain separate from software-GPU readback tests.

## Focused verification

Use the repository toolchain and serialized release test lane. GPU tests must set
`ORR_REQUIRE_GPU=1`; an unavailable adapter is a failure, not accepted evidence.
The focused suites are `orr_remote::yard3d_authoring`,
`orr_editor::{yard3d_authoring,model_bindings,yard3d_models,yard3d_animated,yard3d_shadows}` and renderer
`imported_scene` plus standalone `gpu3d` regression. `ORR_YARD_CAPTURE_DIR`
optionally records the main viewport's PPM readbacks.

The shadow acceptance fixture installs the original static and skeletal packages
into a disposable project, retaining a procedural box and ground. It opens the
real `EditorApp`, checks its native main-viewport texture against a same-device
shadowed reference, and compares a no-shadow control. A moving skeletal shadow
must change pixels whose no-shadow receiver pixels are unchanged. Captures cover
Edit, paused Play 0, Step 30, Pause, Seek 0/30, Stop, verified model reload and
scene reopen. Exact host bytes/checksums match the unbound baseline at every
checkpoint; rendering, bindings and reload leave scene bytes/history unchanged.
Invalid shadow center/radius inputs also preserve target size and visible pixels.

```sh
ORR_REQUIRE_GPU=1 ORR_YARD_CAPTURE_DIR=/tmp/yard-shadows \
  cargo test --release -p orr_editor --features animated-models \
  --test yard3d_shadows -- --nocapture --test-threads=1
```
