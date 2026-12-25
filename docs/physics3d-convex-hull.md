# Convex hull colliders in `orr_physics3d`

The collider lives in `orr_physics3d`. `orr hull` makes one from a model.
There is no editor support.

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

No reflected `hull` variant is added, because that would change every game's
schema. An editor or ERP client sees such a shape as `unknown`.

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
| Faces | 64 | bounds the face tests; a round cloud reaches it at 34 vertices |
| Vertices per face | 32 | bounds the clipped polygon |
| Input coordinates | within 100 | the mass integrals fit in `i128` |
| Thickness | at least 0.05 | same as the smallest shape size |

## Cost

A hull pair tests up to 64 faces against 64 vertices in both directions and up
to 126 x 126 edge pairs, most of them rejected by two sign tests. Narrow phase
work uses stack arrays only. Box, sphere and capsule pairs run the code they ran
before.

Measured per tick with 500 bodies (`cargo bench -p orr_physics3d`, one
performance core of an i7-14700, lowest of five runs with other builds running):

| Case | Time |
|---|---|
| boxes, spheres, capsules, settled (`mixed_settled_500`) | 0.86 ms |
| half small hulls, settling (`hull_mixed_settling_500`) | 2.5 ms |
| small hulls, settling and settled (`hull_settling_500`, `hull_settled_500`) | 6.2 and 7.0 ms |
| 62 face hulls, settled (`hull_round_settled_500`) | 59 ms |

A round hull near the face limit is too slow to use in large numbers. `orr hull`
makes such hulls from round models, so use a sphere or capsule shape there.

## Other limits

- `Game::systems` takes no configuration, so the set has to come from a static
  or another global the game fills before it builds a simulation.
- `raycast`, `sphere_cast` and `validate_static_sleeping_support` take no set
  and ignore hulls. The crate has no overlap query.
- The terrain profile rejects hull bodies.
- Views and the editor do not draw hulls yet, and the editor cannot author them.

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
orr hull rock.glb --out rock.hull [--scale 0.5]
```

The points are the positions of all mesh nodes of the default scene with node
transforms applied, in the rest pose for a skinned model and with morph targets
at their default weights. Only the geometry is read, so materials, textures,
images, normals and UVs do not matter. The command prints a `note:` line (and
`notes` in `--json`) for what changed how the shape was read, and fails with the
name of anything it cannot read, such as required Draco or meshopt compression.
The accepted files are those of `orr_model::import::geometry` (see
`crates/orr_model/README.md`).

A model can have more corners than a hull may have. The command starts from the
points farthest along 26 fixed directions, then adds the point farthest outside
the hull until none is more than 0.002 outside or the next one would break a
limit. It prints the largest distance from a model point to the finished hull.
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
