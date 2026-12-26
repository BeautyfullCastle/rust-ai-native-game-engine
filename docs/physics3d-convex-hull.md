# Convex hull colliders in `orr_physics3d`

The collider lives in `orr_physics3d`. `orr hull` makes one from a model.
`Renderer3D` draws it. The editor draws it and can choose it in the `HullYard` game.

## Where hull data lives

`HullSet` is immutable data built from points and held outside the frame behind
an `Arc`. The physics system owns a handle (`PhysicsSystem::with_hulls`, or
`Scratch::with_hulls` for a direct `step`). Queries take `&HullSet`. Nothing
reads it from or writes it to the frame.

Peers must hold equal data. `HullSet::content_hash` is an xxh3 hash of the
canonical little-endian bytes of every hull. A join and a replay already compare
`build_hash`, which comes from `SessionConfig::build_id`. A game folds the hash
into that id and uses the same value for `Simulation::with_build_id`:

```rust
config.build_id = orr_sim::frame_build_id(GAME_CODE_ID ^ hulls.content_hash());
```

A game that leaves `build_id` at 0 gets no check, as for any other change of
game data. The terrain adapter solves the same problem by keeping its asset in
the frame, which hull data must not do.

## How `Shape` refers to a hull

`Shape::kind` gains `SHAPE_HULL = 3`. The former `_pad` field is renamed to
`hull` and holds the index in the set. Size, byte layout and frame bytes are
unchanged, and it stays 0 for the other shapes. The reflected `Shape` is a
hand-written tagged view that never named the field, so schema and build hash of
games without hulls do not change. `Shape::half` holds the hull's local half
extents, so the broad phase needs no hull data.

The plain `register_reflect` has no `hull` variant, because that would change
every game's schema, and shows such a shape as `unknown`. A game with hulls opts
in as described in "Editing".

## A missing index

An index outside the set, or a step without a set, gives the collider no contacts
and no query hits. The body still takes part in the broad phase and integration.
This is deterministic and cannot panic.

## Building a hull

`Hull::from_points` welds points within 0.001, wraps the exact hull with integer
predicates and merges neighbouring faces that are one plane within 0.001. The
result does not depend on point order or repeats. The hull frame has its origin
at the center of mass and its axes along the principal axes of inertia, so the
solver's diagonal inertia is exact for it. `Hull::origin`, `Hull::orientation`
and `Hull::placement` give the body pose that puts the input points back where
they were. The rotation is rounded to Q16, so a placed vertex can be off by
about 0.001 per 30 units from the origin.

```rust
let hulls = Arc::new(HullSet::new(vec![Hull::from_points(&points)?]));
let body = hulls.body(position, 0, FP::ONE).unwrap();
spawn_body(frame, body, Collider::new(hulls.shape(0).unwrap()));
```

## Limits

| Limit | Value | Reason |
|---|---|---|
| Input points | 256 | the build is cubic in the worst case |
| Vertices | 64 | bounds the support scans and the stack arrays |
| Faces | 64 | bounds the face tests and the edge step; a round cloud reaches it at 34 vertices |
| Vertices per face | 32 | bounds the clipped polygon |
| Input coordinates | within 100 | the mass integrals fit in `i128` |
| Thickness | at least 0.05 | same as the smallest shape size |

## Cost

A hull pair runs these steps and stops at the first that finds a gap:

1. Move the vertices of the second shape into the frame of the first and test
   the faces of the first (up to 64 faces against 64 vertices).
2. Move its faces and edges and test its faces.
3. Test edge pairs. For each edge of the first shape the faces of the second are
   sorted once by side, and only the edges of the second that cross are looked
   at (up to 126 x 64 face sorts, instead of 126 x 126 edge pairs).

A face test stops at the first vertex that shows the face cannot change the
result. All of this is exact: the contacts and the golden checksums are the same
as with the plain search, which `hull/collide_tests.rs` compares against. Narrow
phase work uses stack arrays only. Box, sphere and capsule pairs do not run this
code.

Measured per tick with 500 bodies (`cargo bench -p orr_physics3d`, one
performance core of an i7-14700, before and after executables run in turn six
times, lowest estimate of each):

| Case | Before | After |
|---|---|---|
| boxes, spheres, capsules, settled (`mixed_settled_500`) | 0.88 ms | 0.84 ms |
| half small hulls, settling (`hull_mixed_settling_500`) | 2.5 ms | 2.1 ms |
| small hulls, settling (`hull_settling_500`) | 6.2 ms | 4.0 ms |
| small hulls, settled (`hull_settled_500`) | 7.1 ms | 4.6 ms |
| 62 face hulls, settled (`hull_round_settled_500`) | 57 ms | 19 ms |

Cost grows with the face count. 500 round hulls of one size, settled, per tick:

| Vertices and faces | 10, 16 | 14, 24 | 18, 32 | 22, 39 | 26, 46 | 34, 62 |
|---|---|---|---|---|---|---|
| Time | 4.8 ms | 6.5 ms | 8.1 ms | 11 ms | 14 ms | 23 ms |

(One run of a temporary timing test on the same core, best of eight batches. It
reads higher than the benchmark for the 62 face case.)

Round hulls near the face limit are still slow: 500 of them take more than a
60 Hz tick (16.7 ms), mostly in the edge step. `orr hull` therefore stops at 32
faces unless `--faces` allows more. A sphere or capsule shape costs far less
where it fits.
Small hulls are still about five times the cost of primitives. There is no
bounding box rejection before step 1 and no coherence between ticks: a pair
starts from nothing, so that a rollback gives the same result as a straight run.

## Other limits

- `Game::systems` takes no configuration, so the set has to come from a static
  or another global the game fills before it builds a simulation.
- `raycast`, `sphere_cast` and `validate_static_sleeping_support` take no set
  and ignore hulls. The crate has no overlap query. Sensors report overlaps
  with hulls, see the Sensors section of the crate documentation.
- The terrain profile rejects hull bodies.
- The editor chooses among a game's hulls. It does not make or import them.

## Editing

A game implements `HullCatalog` (the set and one name per hull) and registers
with `register_reflect_with_hulls`. Its `Collider.shape` then also accepts
`{kind: hull, hull: <name>}` in the inspector, in scene files and over ERP.

```sh
cargo run -p orr_editor --release -- --game hull-yard
```

- A name outside the set is refused and the scene does not change.
- A changed shape (any kind or size) sets the body's `inv_mass` and `inv_inertia`
  from that shape at density 1, in the same undo step. Set other values afterwards.
  A shape changed during Play keeps the old mass.
- A game that uses sensors also calls `register_sensors_reflect` after it. `Collider`
  then has an on/off `sensor` field, off in a scene file that leaves it out.
- The viewport gets the meshes from `EditorGame::hull_meshes`, which is empty for
  games without hulls. A new game with hulls adds its set there.

## Drawing

```mermaid
flowchart LR
    set[HullSet] -->|orr_gfx_view::hull_meshes| meshes[one flat shaded mesh per hull]
    meshes -->|Renderer3D::set_hull_meshes, once| gpu[vertex and index buffer]
    frame[Frame: Body and Collider] --> extractor[Extractor3: Shape3::Hull]
    extractor -->|ViewWorld3, interpolated| list[RenderList3D::hull]
    list --> draw[one instanced draw per hull]
    gpu --> draw
```

A game writes three things:

```rust,ignore
// Once, after the renderer is made. The view reads the same static as the sim.
renderer.set_hull_meshes(&orr_gfx_view::hull_meshes(&HULLS));
// In the extractor, for a collider with `shape.kind == SHAPE_HULL`:
let shape = Shape3::Hull { hull: shape.hull, half: fp_to_vec3(shape.half).to_array() };
// When the render list is filled from the view items:
Shape3::Hull { hull, .. } => list.hull(position, rotation, hull, &material),
```

The mesh is in the hull frame, which is the body frame, so the body pose places
it. Each face of `Hull::face` becomes a triangle fan with the face normal on
every corner, wound counter-clockwise from outside like the other meshes. The
floats are made in `orr_gfx_view`, a view crate.

Hulls use the pipelines, shaders and instance buffer of the built-in shapes, so
lighting, shadows, MSAA and materials are the same. A list without hulls issues
the same GPU commands as before. An index without a mesh (outside the set, or no
`set_hull_meshes` call) draws nothing.

A composed frame draws the hulls of its `ImportedBatch::Procedural` list, after
`set_hull_meshes` on that batch's renderer. Frustum and occlusion culling leave
hidden hulls out of the main pass only, and hulls hide nothing. Each hull index in
a list counts as one draw against the model draw and caster budgets.

The sample is `HullYard` (`orr_games::hull_yard_game`). A sensor zone in its middle
reports enter and exit as game events, and `bodies_inside` counts the dynamic bodies
in it. A sensor is drawn as a wire in its own color by `yard3d_view::fill_list` (a hull
as its half extent box), casts no shadow, is left out of the irradiance bake, and is
picked only where no solid is under the pointer.

```sh
cargo run -p orr_sample --release --bin hulls
cargo run -p orr_sample --release --bin hulls -- --frames 180 --screenshot hulls.png
```

| View | A hull body shows as |
|---|---|
| `Renderer3D` (the `hulls` sample, the 3D yard window) | its faces |
| composed frames (`ImportedSceneRenderer`) | its faces, also in sun and spot shadows and motion vectors |
| the editor viewport (`HullYard`) | its faces |
| inside `with_surface` | the built-in material, not the surface shader |
| view stream, and so its browser and terminal clients | a box of its half extents |
| editor picking, framing and selection outline | its bounding box |
| editor irradiance bake | refused as unsupported static geometry |
| `orr_app` | nothing (its extractor has no hull shape) |

## Hull files

Design: an authoring command reads a model and writes the few points of its
hull. The game reads the points and builds the hull with `Hull::from_points`,
the same code and checks as for hand written points. The file holds no faces,
mass or inertia, so it cannot describe an inconsistent hull.

```mermaid
flowchart LR
    model[model.gltf or .glb] --> command[orr hull]
    command --> file[hull file: integers]
    file --> reader[Hull::from_file_bytes]
    reader --> hull[Hull::from_points]
    hull --> set[HullSet]
```

The command (`orr_cli`) uses floats and `orr_model`. The reader and the writer
(`orr_physics3d`) use neither.

### Format, version 1

All numbers are little endian.

| Bytes | Content |
|---|---|
| 4 | magic `ORRH` |
| 4 | `u32` version, 1 |
| 4 | `u32` point count, at most 256 |
| 12 per point | `x`, `y`, `z` as `i32` raw `FP` (1/65536 unit), model coordinates |

The reader rejects another magic or version, a count over the limit, missing
bytes, extra bytes and points that make no hull.

### Making a file

```sh
orr hull rock.glb --out rock.hull [--scale 0.5] [--faces 32]
```

The points are the positions of all mesh nodes of the default scene with node
transforms applied, in the rest pose for a skinned model and with morph targets
at their default weights. Only the geometry is read, so materials, textures,
images, normals and UVs do not matter. The command prints a `note:` line (and
`notes` in `--json`) for what changed how the shape was read, and fails with the
name of anything it cannot read, such as required Draco or meshopt compression.
The accepted files are those of `orr_model::import::geometry` (see
`crates/orr_model/README.md`).

A model can have more corners than a hull may have. The command starts from a few
of the points farthest along 26 fixed directions, then adds the point farthest
outside the hull until none is more than 0.002 outside, or the next one would
break a limit or go over `--faces` (8 to 64, default 32). It prints the largest distance from a model point to the finished hull.
The same model and options give the same bytes.

### Loading in a game

```rust,ignore
static HULLS: LazyLock<Arc<HullSet>> = LazyLock::new(|| {
    let rock = Hull::from_file_bytes(include_bytes!("../assets/rock.hull")).expect("rock hull");
    Arc::new(HullSet::new(vec![rock]))
});

// `Game::systems` takes no configuration, so it reads the static.
fn systems() -> Vec<Box<dyn System<Self>>> {
    vec![Box::new(PhysicsSystem::<Self>::with_hulls(HULLS.clone()))]
}

// Peers with other hulls are refused at join.
config.build_id = orr_sim::frame_build_id(GAME_CODE_ID ^ HULLS.content_hash());
```

The hull frame is centered on the center of mass and turned to the principal
axes. To put a collider where the model would be drawn, spawn the body with
`Hull::placement`:

```rust,ignore
let (position, rotation) = hull.placement(model_position, model_rotation);
let body = HULLS.body(position, 0, FP::ONE).unwrap().with_rotation(rotation);
spawn_body(frame, body, Collider::new(HULLS.shape(0).unwrap()));
```
