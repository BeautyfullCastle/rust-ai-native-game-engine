# {{name}}

A small 2D game made with the Orrery engine. Move the blue square with the arrow keys or W A S D and collect the yellow coins.

## Run

```sh
cargo run --profile iterate
```

The first build compiles the engine and takes several minutes. Later builds only compile what changed.
`cargo run --release` builds the version to share.

To save a picture of the game after 240 ticks without playing:

```sh
cargo run --profile iterate -- --ticks 240 --screenshot shot.png
```

## Change

- `src/main.rs` holds the whole game: the rules first, then the drawing.
- `Cargo.toml` points at the engine folder. Update the two `path` values if you move the engine.
- The engine tutorial is in `docs/tutorial` of the engine folder.
