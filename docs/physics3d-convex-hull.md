# Convex hull colliders in `orr_physics3d`

Stage 1: the physics crate only. No model import, no editor support.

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

## Other limits

- `Game::systems` takes no configuration, so the set has to come from a static
  or another global the game fills before it builds a simulation.
- `raycast`, `sphere_cast` and `validate_static_sleeping_support` take no set
  and ignore hulls. The crate has no overlap query.
- The terrain profile rejects hull bodies.
- Views and the editor do not draw or author hulls yet.
