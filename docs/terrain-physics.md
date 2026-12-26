# Optional bounded terrain physics

This is a **static-heightfield slice of #102** for dynamic spheres, capsules,
boxes and convex hulls, with static and kinematic bodies beside them. The wider
terrain collision issue remains open. It does not implement a moving terrain
mesh, editable collision geometry during play, or swept continuous collision
detection (CCD). Fast bodies are stopped by speculative contacts and a depth
limit, described under "Fast bodies and presses".

The optional `orr_terrain_physics3d` crate joins `orr_terrain`, `orr_ecs`, and
`orr_physics3d`. Core ECS does not depend on terrain. Existing convex physics and
ordinary Yard3D hosts retain their original entry points; opt in explicitly with
the `terrain-physics` feature and the `terrain-yard3d` game.

## Run the authored example

From the repository root:

```sh
cargo run -p orr_remote --features terrain-physics --bin orr_remote_host -- \
  --game terrain-yard3d --scene scenes/terrain_sphere.scene.yaml --dev-no-auth
```

The native editor uses the same host admission and simulation:

```sh
cargo run -p orr_editor --features terrain-physics -- \
  --game terrain-yard3d --scene scenes/terrain_sphere.scene.yaml
```

For local agent access to that editor's host, add
`--erp 127.0.0.1:7777 --erp-dev`. Use the ordinary `orr status`, `orr scene`,
`orr sim start`, and `orr sim step 120` workflow against that endpoint. Do not run
the standalone host and editor listener on the same port at the same time.
`--dev-no-auth`/`--erp-dev` are local development modes, not deployment defaults.

`scenes/terrain_level.scene.yaml` uses the same ground with a static box as a
bridge over the hole, a static wall of length 20, a crate and a ball.

The fixture contains two radius-0.5 dynamic spheres: one falls onto a solid patch
and the other falls through a two-by-two-cell hole. The host runs at 60 Hz with
seed 42, build ID 0, and two idle input slots. It has no player-spawn system,
rain, walls, recycling bounds, or hidden floor proxy.

The checked-in pin resolves `scenes/terrain/sphere_demo.orrt`. Its canonical
SHA-256 is:

```text
def69009fd03724f628d6f8a2c4e1bd8da147450db183307ef0c2ffab238d465
```

These are launch instructions, not a claim of a successful native-window smoke
run. Headless integration tests, compilation, and offscreen rendering evidence
must be reported separately from actual interactive window verification.

## Static and kinematic bodies

Static and kinematic bodies may stand next to, above or inside the terrain. They
never collide with it: the author places them, so a floor or a wall may be sunk
into the ground. Dynamic bodies collide with the terrain and with them.

- A dynamic body at rest on a static or kinematic body falls asleep, also when
  that body overlaps the terrain
- A kinematic body moves by its own `vel` and `omega`, as in ordinary physics.
  A moving one wakes the sleepers it touches, and they ride on it through
  friction. The game has to change its velocity; `TerrainYard3D` has no system
  that drives it
- Speed limits of the configuration apply to the authored velocity of every
  body, and every body center stays within -1024 to +1024. A kinematic body that
  drifts out of that range refuses the step
- A kinematic body that presses a dynamic body into the terrain overlaps it. The
  dynamic body stays on the ground (see below)
- As for every body in a terrain world, call `wake` after moving a support by
  writing its position. A restored sleeper without support refuses the step

The size limits of dynamic bodies belong to their terrain contacts. The smallest
size keeps the substep displacement and penetration guards usable, and the
largest keeps the candidate triangle and contact budgets and the cached impulses
bounded. A body without terrain contacts needs none of them, so static and
kinematic shapes take the sizes of ordinary physics: sphere and capsule radius
and box half extents 0.05 to 1000, capsule half length plus radius at most 1000,
hull bounds at most 100 (the hull builder's limit). Contacts between bodies are
those of ordinary physics, including its precision on very large shapes.

## Authoritative state and admission

The complete collision asset belongs to the `Frame`:

- `TerrainAsset` is a registered Pod singleton with the full 32-byte SHA-256,
  width/depth, world X/Z origin, spacing, collider entity, and list handles
- Distinct registered `FrameList<TerrainHeight>`, `FrameList<TerrainHole>`, and
  `FrameList<TerrainIdentityByte>` pools hold every row-major height, every
  canonical 0/1 hole flag, and every identity byte
- A real entity carries `HeightfieldCollider`: full revision reference,
  friction, restitution, layer, and mask. It deliberately has no convex `Body`
  or `Collider`; attaching either is an invalid ambiguous terrain object
- The normal physics `PhysicsState`/`FrameList<ContactCache>` owns persistent
  warm-start impulses and sleep-relevant contact references

Consequently `Frame::checksum`, cloning/`copy_from`, and ORRF byte snapshots cover
all inputs that can affect terrain collision, including identity and hole data.
There is no authoritative pointer-keyed cache, editor document, or filesystem
lookup during a simulation step. Reconstructing a `Terrain` or a render mesh from
these lists produces a derived read-only value.

`asset::register` registers terrain types without registering core physics.
Call `orr_physics3d::register` separately. `admit_heightfield` accepts canonical
bytes, an expected **full** revision, and explicit material/filter state. It
validates format, canonical encoding, all revision bytes, and the collision
profile before allocating any lists or entity. Every returned error leaves the
entire frame unchanged. A second admission is rejected, including an otherwise
identical asset; this slice has no in-place replacement API.

`terrain_view` validates the frame's references, live collider, content lengths,
canonical identity/hole encoding, numeric profile, material, and SHA-256 before
borrowing geometry. The canonical digest is recomputed from frame content, not
trusted because a snapshot's ordinary checksum happened to pass. Snapshot
checksums establish byte integrity, not semantic validity of arbitrary Pod
values. `reconstruct_terrain` offers an allocating read-only reconstruction for
consumers that need the existing terrain API.

### Scene and editor lifecycle

`TerrainScenePin` is authored scene data: a length-delimited source path and
asset identity, all 32 revision bytes, and material/filter values. Its Pod byte
arrays have zero tails. The source path is host admission metadata, not runtime
asset authority.

`LocalTerrainAdmission` fixes a root at the original scene's parent directory.
Every initial load and rebake reads a bounded regular `.orrt` file under that
root and verifies both the complete identity and full revision. Absolute asset
paths, parent traversal, empty or dot segments, backslashes, colons, symlink path
components, and `.orr` path segments are rejected. ERP-supplied save paths cannot
expand this authority root. Source contents changed without an updated pin are
refused on the next bake; deleting the source after successful admission does
not remove collision geometry from an already-running frame.

The generic fallible `BakeAdmission` hook runs on an isolated candidate after
ordinary scene baking. Field and singleton edits cannot bypass it through the
fast patch path. Loads, rebakes, structural edits, undo/redo, proposal staging,
and proposal acceptance use the same admission path. A failed candidate keeps
the live scene, frame, GUID allocation state, revision, and history intact.
Proposal acceptance stages the whole operation list, so a successful prefix
cannot leak if a later asset read fails. Open admitted transactions retain a
pre-transaction frame/scene snapshot; rollback restores it without needing the
external asset to still exist.

Ordinary save of the authored document is supported. Opening a different path,
Save As, live play edits, raw play debug mutation, and play-frame scene capture
are disabled in this first terrain host. Capture is especially unsafe without a
policy for excluding derived runtime entities from a new authored scene. Stop
play before editing. To change collision content, update the cooked asset and
its complete pin, then admit a fresh baked frame; this is not live collision
painting.

The editor's terrain presentation is reconstructed from admitted frame lists
through the read-only `FrameView`. Its source is the same content used by
physics; a separate editor terrain document cannot silently become simulation
authority.

## Geometry and contact semantics

Coordinates are Y-up, with the heightfield laid out in world X/Z. For each cell,
`a` is its minimum-X/minimum-Z vertex, `b` is +X, `c` is +Z, and `d` is the
opposite corner. Collision uses the canonical triangles `[a,c,d]` and `[a,d,b]`,
matching `Terrain::triangles`, vertex positions, and the piecewise-planar
`sample`/`surface` APIs. It does not substitute bilinear interpolation.

The narrow phase computes the closest point on each **finite** candidate
triangle using checked integer intermediates. A contact may belong to a face,
finite edge, or vertex. Face normals point toward the sphere, so the surface is
two-sided. Outer rims and hole boundaries use their actual finite-edge/vertex
normal, rather than an invented vertical wall. A sphere can pass under the
heightfield and encounter its underside.

### Capsules, boxes and hulls

They use the same solver seam and one contact per point. No second narrow phase
exists beyond these three sources:

- **Capsule ends**: the sphere query above at both end centers
- **Box and hull corners**: the plane of the triangle vertically under or over
  the corner, as a one-sided plane. The side faces the body center. A corner
  deeper than the inner radius gives no contact. The feature id is the corner,
  so warm starting survives a move to the next triangle
- **Convex ridges and rims** (grid edges whose two triangles fold downward seen
  from above, and edges with one triangle): the edge goes as a radius-zero
  segment through the narrow phase of body pairs
  (`orr_physics3d::segment_contacts`). The normal must point away from both
  faces of the edge

A straight part of a convex body can only reach into a heightfield between its
own corners over a ridge or a rim, so flat and hollow edges give no contact.
Nothing therefore catches on the inner edges of flat ground. Edges are tested as
convex seen from above only: a body under the heightfield meets the corners and
rims, not the underside of a valley.

The heightfield is one asset with no chunks, so there is no chunk border.

The inner radius is the smallest half extent of a box, the capsule radius, or the
distance from a hull's center of mass to its nearest face. The depth guard applies
to a sphere of that radius at the body center, and to both capsule end spheres.
That center sphere also gives contacts when the body moves more than a quarter of
the inner radius per substep, or when the terrain is already an eighth of it
inside the sphere.

Hulls need the hull set: step with `Scratch::with_hulls` and validate a restored
frame with `validate_frame_with_hulls`. A hull must have an inner radius of
0.25 to 8 and vertices within 14 of its center of mass. `TerrainYard3D` has no
hull set and refuses hulls.

A hole removes both triangles of its cell. There is no bottom surface, hole
wall, infinite plane, or implicit collision outside the terrain boundary. A
sphere still touches a neighboring solid rim if its radius reaches that rim.
This geometric reach differs from the point-sampling API's ownership rule at
cell seams; collision considers the finite neighboring triangles themselves.

Mesh-wide feature keys distinguish vertices, edges, and faces. Shared features
are deduplicated deterministically. Incident-triangle tangent tests reject an
internal edge/vertex that is not a local distance minimum, preventing flat
triangle diagonals and cell seams from acting as spurious obstacles. Real ridge
or rim contacts remain. Each constraint retains its own normal, including
multiple normals for one body–terrain pair.

The optional `step_with_static_contacts` solver seam converts the admitted
collider into an immovable scratch contact object. Contacts refresh from current
poses before every solver substep and once after final integration for
validation and final cache/sleep ownership. Removed support cannot leave a stale
endpoint cache or put a sphere to sleep above a hole. It uses the ordinary material mixing, filtering, friction,
restitution, warm starting, sleeping, impulse wake-up, and integration machinery.
Scratch is disposable and safe to rebuild after rollback. It does not carry
persistent terrain samples or persistent contact authority.

The provider path uses checked wide intermediates for constraint preparation,
velocity targets, warm starting, impulse sweeps and friction-cache storage.
An unrepresentable narrow solver intermediate returns `NumericOverflow` before
frame publication. This protects over-constrained or malformed states beyond the
ordinary admission limits; it never silently wraps release arithmetic. The
original convex-only fast solver and its checksum goldens are unchanged.

Support loss is tracked across the entire substep sequence, including incoming
cached support, and is cleared only by reacquired endpoint support. Under nonzero
gravity, the optional path sleeps only islands connected through positive-normal-
impulse endpoint contacts to immovable support whose normal opposes gravity.
Terrain contacts must be within `linear_slop`; ordinary convex contacts retain
their existing `contact_margin` collision skin, or the separation at which the
row began when that is larger (box edge pairs can start just beyond the margin). A disconnected falling cluster,
far speculative terrain proximity, or sideways/ceiling contact cannot ground an
island. Friction-only wall support conservatively stays awake. Zero-gravity free
sleep and the original no-provider sleep behavior remain unchanged.

Already-sleeping restored frames receive the same support check before the idle
shortcut. Read-only temporary scratch enables all dynamic bodies only for
contact discovery, rebuilds current ordinary and terrain contacts, matches full
pair/feature cache keys, and derives connectivity without trusting saved island
labels. Unsupported sleepers return an atomic error; legitimate grounded stacks
remain byte-identical. Explicit and orphan waking are preserved. The callback
may therefore receive an additional read-only validation call containing
sleepers. This bounded validation is repeated at public adapter boundaries;
no performance improvement is claimed.

## Explicit numerical profile

All simulation quantities use Q48.16 `FP`; one raw unit is 1/65536 world unit.
The collision profile is intentionally narrower than the standalone asset
format. Bounds are inclusive except where marked otherwise.

### Asset profile

| Quantity | Limit |
| --- | --- |
| Vertices along each axis | 2–65, at most 4096 cells |
| Origin, far X/Z edge, and every height | −1024 to +1024 |
| Cell spacing | 0.25–16 |
| Height difference across an axis-adjacent edge | At most 16 |
| Identity | Canonical `orr_terrain` identity, 1–256 bytes |
| Admitted terrain assets | Exactly one for the terrain host |
| Terrain transform | Static, world-aligned; no attached convex body/shape |

The asset API accepts friction 0–100 as a stored collider material. The bounded
runtime profile tightens terrain friction to 0–2, matching ordinary colliders;
the host validates that runtime profile before publication.

### Runtime profile

| Quantity | Limit |
| --- | --- |
| Ordinary physics bodies | At most 512; each Body has exactly one Collider |
| Dynamic body shapes | Sphere or capsule radius 0.25–8 (capsule half length plus radius at most 8), box half extents 0.25–8, hulls as above |
| Static and kinematic shapes | Sphere or capsule radius 0.05–1000 (capsule half length plus radius at most 1000), box half extents 0.05–1000, hull bounds at most 100 |
| Body center coordinates | Each axis −1024 to +1024 |
| Dynamic inverse mass | 65 raw units (mass about 1008) to 64 |
| Principal inverse inertia | Each axis 0–1024 |
| Linear/angular damping | 0–64 |
| Linear speed cap | Greater than 0, at most 160 per axis |
| Angular speed cap | 0–64 per axis |
| Gravity | Each axis −128 to +128 |
| Collider friction / restitution | 0–2 / 0–1 |
| Collider flags and explicit padding | Zero |
| Quaternion components | −1 to +1 with 1/256 slack for rounding; squared norm within 1/256 of one |
| Tick duration | Greater than 0, at most 1/30 second |
| Substeps / velocity iterations | 1–64 / 1–16 |
| Substep duration | At least one raw fixed-point time unit |
| Baumgarte / linear slop | 0–1 / 0–0.0625 |
| Contact margin | 0–0.25 |
| Restitution threshold / correction speed | 0–128 / 0–16 |
| Sleep linear/angular speed / sleep ticks | 0–1 / 0–65535 |
| Candidate triangles per query | At most 4096, counting hole cells |
| Retained contacts per body refresh | At most 64 |
| Persistent cache entries | At most 65536; sorted unique live-entity keys |
| Cached normal / per-axis tangent impulse | 0 to 2^29 / −2^31 to +2^31 |
| Substep reach (speed cap, plus spin times the shape's outer radius) | At most the 2 unit contact query margin |

The impulse bounds cover 512 bodies of the largest mass changing speed by 560
in one substep (2.9e8). Every narrow conversion of the solver is checked, so an
intermediate outside the Q48.16 product range refuses the step and never wraps.

A large mass ratio is a solver question, not an arithmetic one. With the default
single velocity iteration the light body under a heavy one keeps a downward
speed. Therefore, in every substep, a body whose contact island holds a dynamic
body of 16 times its mass or more has its immovable contacts (terrain, static
and kinematic bodies) solved once more, after all others, in ordinary and terrain
physics. Islands with smaller ratios do not take this pass. Without it a mass-1
cube was pressed into the ground and the step refused from mass 125 at speed 16;
with it 1000:1 runs at speeds up to 32 (spheres, cubes and capsules, also on a
static slab). This is not a guarantee for every pile.

A hit on a body that rests on something presses that body between two contacts,
and the few solver sweeps do not converge: both used to leave upward (at speed 16
about 5 units/s at equal mass and 18 at 16:1, restitution 0). Such a chain is now
held back once per substep, support first, in ordinary and terrain physics. A
contact between two dynamic bodies is a hit when it closes faster than 1 at the
start of a tick, and stays one while the pair or the body under it overlaps by
more than one and a half `linear_slop`; `ContactCache::squeezed` carries this
across ticks. Contacts with restitution keep their bounce and are not held.

For one box or ball on a resting box, up to 64:1 and speed 16, the rebound stays
at about 1.4 units/s or less (30 drop heights each). The hit is first seen up to
one tick of travel deep; the overlap can be up to about 0.1 more than it was with
the rebound, and it is gone within a second. Stacks of three rebound much less
than before but not below that: up to 7 units/s at 4:1 and 16 at 16:1, and under
16 times or more they can still fall over, with deeper overlap. A resting body on
a much lighter one may also slide off it (seen from about 256:1).

A tick costs, on the machine used for this work (release code, several runs,
varying by about two times with other load): 100 bodies about 2 to 4 ms, 512
bodies about 3 to 33 ms depending on shape and packing, capsules highest.

These independent bounds are necessary but not sufficient: the reach and depth
checks must also pass. Large or long bodies over finely spaced terrain can
exceed the candidate budget or the 64 contacts even when every input fits the
table; that step is explicitly refused.

`terrain_config()` uses the ordinary 60 Hz/eight-substep configuration with
linear and angular caps of 16. Raise `max_linear_speed` (up to 160) for faster
bodies; no extra substeps are needed. Do not reuse ordinary physics' default
speed cap of 500 for terrain.

At the crate adapter boundary, a body whose two-way collision filter excludes
terrain can continue using ordinary convex physics within the numeric profile. A
static or kinematic hull needs the hull set when its filter permits terrain. The
`TerrainYard3D` host is stricter: authored physics objects must be spheres,
capsules or boxes, of any body kind.

## Fast bodies and presses

The solver refreshes contacts every substep and clamps velocities before
integration. For raw per-axis speed cap `V_raw` and maximum raw substep duration
`h_raw = ceil(dt_raw / substeps)`, a substep displaces a center by at most
`D_raw = ceil(3 * V_raw * h_raw / 65536) + 3` in L1 length. Contacts are gathered
within `D` or more (the contact margin, at most 2), so a substep cannot reach
terrain that has no contact.

After the velocity solve, and before integration, approach speed that would end
the substep deeper than 3/8 of the inner radius along a contact normal is removed
from the dynamic body (`StaticContact::max_depth`). The solver's few sweeps leave
such speed when a heavy body lands on the one below, and the pass also covers
fast rotation. It never asks for a separating speed, so it throws nothing; the
ordinary position correction removes the remaining overlap. Shallow contacts are
not touched, so scenes without deep contacts or very fast bodies step bit for bit
as before.

At the initial boundary, every substep and the final boundary, the nearest
distance from the center sphere and the capsule end spheres to the terrain must
be at least half their radius plus 8 raw units. A state that fails is refused
atomically. A body spawned or teleported that deep is still an error.

A kinematic body cannot give way. When a dynamic body touches the terrain and a
kinematic body presses it into that surface nearly head on (within about 25
degrees of the contact normal), the pair's contact is dropped for that tick: the
dynamic body stays where it is and the two overlap. Pushing along the ground is
unchanged.

This is **not swept CCD**. It does not find the exact time of impact or promise
first grazing contact. What it does not cover:

- A kinematic body pressing a stack is not dropped for the upper body, so the
  bodies can be squirted out sideways, up to the speed cap, as between two solid
  boxes in ordinary physics. The step is not refused
- A kinematic press at more than about 25 degrees from the surface normal is an
  ordinary contact and can squirt the body out in the same way
- Contacts between dynamic bodies have no such limit: fast bodies can pass
  through each other as in ordinary physics
- Above a cap of 32, long or thin bodies on terrain spaced 0.25 can exceed the
  64 contacts of one body and refuse the step

`terrain_step` leaves the entire frame unchanged on a returned error, including
errors detected after solving. The host then records a bounded diagnostic in
`TerrainStepStatus` and stops further physics; it never silently switches to
convex-only stepping or installs a fallback floor. That explicit failure status
is the host's intentional state change, separate from the rejected physics step.

## Verification and remaining scope

Focused verification commands:

```sh
cargo test -p orr_terrain_physics3d --test frame_assets
cargo test -p orr_terrain_physics3d --test terrain_physics
cargo test -p orr_physics3d --test static_contacts
cargo test -p orr_edit --test bake_admission
cargo check -p orr_remote --features terrain-physics --bin orr_remote_host
cargo check -p orr_editor --features terrain-physics
```

Asset tests cover full-revision rejection, malformed canonical bytes, profile
edges, byte-for-byte atomic failures, every authoritative checksum field,
snapshot reconstruction without the original asset object, and rejection of
semantically invalid restored Pod state. Geometry/runtime tests exercise actual
falling and resting spheres, slopes, friction, sleeping/wake-up, ridge/rim
response, seams, holes, finite boundaries, filtering, fast landings and
kinematic presses, candidate budgets, and deterministic rollback with fresh scratch.
Admission tests cover history, proposals, GUID preservation, and asset loss
between operations. These tests do not substitute for measuring performance,
cross-target checksum testing, or interactive native-window verification.

Still outside this slice, and therefore **#102 remains open**:

- Terrain contacts for arbitrary meshes
- Swept CCD and recovery of bodies that start deep inside the terrain
- Multiple terrain assets, streaming/chunking, rotated/scaled/moving terrain
- Live terrain deformation or replacement with explicit cache invalidation
- A general play-capture policy for derived asset entities
- A broader authored asset package/resolver lifecycle beyond the confined local
  scene-relative pin used by this host
