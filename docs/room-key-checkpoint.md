# Room key checkpoint

`room-checkpoint` is an optional, default-off feature of `orr_sample`. It saves one
milestone of an authored Room Escape game: the key has been taken. It never saves a
Frame, position, physics cache, input history, camera, HUD state, win state or
replay. Resume rebuilds the admitted initial scene at its authored spawn and sets
only `RoomRun.key_collected = 1`. Simulation crates and golden checksums are
unchanged.

## Authoring

Start from a Room project with authored Room UI (`room-escape-ui-3d-v1`). Change the
manifest to schema 3 and declare the checkpoint profile with your own UUIDv4:

```json
"progress": {
  "schema": 1,
  "game_id": "12345678-1234-4234-9234-123456789abc",
  "profile": "room-key-checkpoint-v1"
}
```

The package contract accepts this profile only for `room-escape-v1` with
`room-authored-v1` UI. One project declares either this profile or the clear record
(`room-escape-clear-v1`, [room-clear-progress.md](room-clear-progress.md)), not both.
There is no creator flag or editor panel yet; edit the manifest by hand.

## Running

Build the standalone player with `room-checkpoint` (it includes `room-progress` and
`room-ui`) and launch the ordinary windowed route:

```
cargo run --release -p orr_sample --features room-checkpoint --bin room_escape -- --project PATH
```

Admission is explicit: only `ProgressSupport::WithCheckpoint` admits the profile.
Builds with `room-progress` alone, the editor (`Unsupported`) and the exporter
(`MetadataOnly`) refuse a checkpoint project instead of ignoring it.

On the Title and Menu screens the player shows a chooser instead of the authored
screen:

- **Resume** (only with a saved key): authored spawn plus the key.
- **New Game**: clears the saved key, then starts at the spawn. If the clear cannot
  be saved, the current run is kept.
- **Continue current session** (Menu only), **Restart session** (keeps the saved
  key) and **Quit**.

The first authoritative step that holds the key saves it once per run. A restored
key is not saved again. The window title shows the checkpoint status.

## Storage

The record lives in `$XDG_DATA_HOME/orrery/games/<game_id>/room-key-checkpoint-v1/<digest>/`
(`%LOCALAPPDATA%\…` on Windows), outside the project and export bundle, as
`checkpoint.json` with a backup and a lock. It uses the shared progress transport of
the clear record (lock, staged write, fsync, backup, identity checks), but unlike the
clear record its value can go back to 0. The digest is the clear record's gameplay
digest, so a gameplay change starts a separate checkpoint. Malformed or foreign
files are kept read-only, never replaced.

## Limits

Tests drive the real App step, Resume, New Game, Restart and failed-reset paths with
an injected store, and render the chooser offscreen. They do not click the chooser
in an OS window, and Windows has not been run. Export does not support checkpoint
projects.
