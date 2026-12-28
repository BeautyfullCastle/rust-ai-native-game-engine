# Static game starter

Two genuine external games use one immutable `StaticGameRegistry`, the single
`EditorGame::Registered` route and application-owned typed hosts/bridges. Adding
a third game changes this application, not an engine game enum. No VM, dynamic
library loader, discovery, generated art, tiles or model pipeline. The original
headless/editor paths remain; concrete native players and one-target packaging
are described below.

From the repository root, using a supported Rust toolchain:

```sh
cargo run -p orr_static_starter --bin editor -- delivery examples/static-game-starter/scenes/delivery.scene.yaml
cargo run -p orr_static_starter --bin editor -- switchboard examples/static-game-starter/scenes/switchboard.scene.yaml
cargo run -p orr_static_starter --bin player -- delivery examples/static-game-starter/scenes/delivery.scene.yaml
cargo run -p orr_static_starter --bin player -- delivery examples/static-game-starter/scenes/delivery.scene.yaml trace.json
cargo test -p orr_static_starter --test acceptance
```

If the unoptimized build runs too slowly, add `--profile iterate`: optimized, but a
one-line logic change rebuilds the editor in seconds instead of a minute or more
([timings](../../docs/logic-iteration-speed.md)). Deliver with `--release`.

The editor starts in edit mode. Inspect/drag the courier or change Delivery.goal;
Save As preserves this registration. Enter Play and use the editor's focused
keyboard-control mode: WASD/arrows moves one unit per tick. Space at the yellow
goal wins (green courier). Release then press Space to restart. The second game
uses a fixed-point selection input and a four-bit Board singleton instead of
courier motion: left/right selects a switch, Space toggles, matching target wins.
Holding directions repeats each tick; Space is edge-triggered. Default target 5
means switches zero and two. Edit Board.target before Play to change the puzzle.
The upper square row shows the authored target; the lower circle row shows the
current switches, both ordered zero to three from left to right. Green means on
and gray means off. The native title and editor hint explain this read-only cue;
pausing, winning or restarting does not replace the authored target.

The saved `--project` command-mode route instead supplies one-shot Move/Select
buttons and the same semantic ERP intents. It can complete both unchanged stock
scenes without relying on keyboard hold duration. See the
[registered navigation contract](../../docs/registered-starter-navigation.md)
for controls, interruption handling and the required build-identity migration.

The source `player` binary is deliberately HEADLESS, not a native
standalone game or packaged export. Both it and the editor host load exactly the
same scene through `document<G>`, initial-state admission, seed 42, tick rate 60
and explicit build identity. Acceptance tests drive non-idle inputs through ERP,
compare every sampled checksum with the source PlaySession, and verify replay,
seek, restart and rejection of mismatched contracts. They test editor lifecycle
logic without a window: they do not establish rendered frames, keyboard focus,
native GUI acceptance or packaged export. Those remain separate gates.

All simulation uses fixed-point/integer state. Views receive owned snapshots and
only read FrameView. In editor play, input arrives through the existing ERP
managed-input path; this integration supplies no alternate input queue or simulation authority.
Host auth, listener, work-status and scene services are retained. Unknown game
names fail closed. Admission rejects malformed runtime state; play debug edits
are disabled. Restart resets gameplay, while host restart reloads the saved
scene. Build IDs must change when gameplay or input layout changes.

Optional trace.json is a finite JSON array of steps, each with exactly `ticks`
and `input`. Example delivery win:

```json
[{"ticks":4,"input":{"dx":1,"dy":0,"deliver":0}},
 {"ticks":1,"input":{"dx":0,"dy":0,"deliver":1}}]
```

The complete trace is validated before running: maximum 64 KiB, 64 steps and
600 total ticks; positive integer tick counts; exact reflected fields; finite
bounded held-key/navigation-pulse input domain only. No scripts or arbitrary commands. Without a trace,
the player runs 60 idle ticks. Acceptance launches the actual headless player binary for both games from a
scene-only temporary working directory and compares nonzero win traces and idle
checksums. The editor is exercised through its CPU library APIs, not launched as
a native window by these tests. This proves working-directory relocation, not source-hidden packaging.

## Required hosted native-window acceptance

The separate `native-acceptance` feature selects the `native_window` integration
test. The existing hosted Linux gate builds a SHA-bound test executable, checks
its exact one-test inventory, and runs it under Xvfb with Mesa software Vulkan.
Both delivery and switchboard must produce successful receipts and four actual
EditorApp framebuffer PNGs (edit, won, neutral, reopened). Missing renderer,
display, source/run provenance, either game, input-release acknowledgment or
expected pixels is a failure, not a skipped success.

The fixture clicks actual viewport/Play/Take-control controls and supplies queued
egui raw key/focus events. Its non-rendering harness only locates toolbar widgets;
all evidence PNGs come from native eframe screenshot events. It checks separate
Escape/focus release, one neutral tick, Space restart, reopened identity and no
automatic re-claim. Compiled source SHA, executable hash, exact admitted contracts,
scene hashes, typed states and image hashes accompany the captures.

This proves the native App path on a virtual X11 display using software Vulkan.
It does not prove physical OS keyboard/focus delivery, a physical GPU, a native
standalone player, source-hidden deployment, or packaged export. Local compilation
and lint alone do not establish this acceptance; exact published-SHA hosted
receipts must pass the independent validator.

## Concrete native games and one-target bundles

`delivery-player` and `switchboard-player` are separate concrete windowed game
executables. They reuse the engine's `InProc` bridge, `PlaySession`, input map and
window renderer; they do not host the editor or its UI. Build these without the
package's default `editor` feature:

```sh
cargo run -p orr_static_starter --no-default-features --features standalone --bin delivery-player -- --scene examples/static-game-starter/scenes/delivery.scene.yaml
cargo run -p orr_static_starter --no-default-features --features standalone --bin switchboard-player -- --scene examples/static-game-starter/scenes/switchboard.scene.yaml
```

Both start paused. Enter explicitly starts/resumes; WASD/arrows move/select and
Space acts or restarts after a win. Escape or focus loss clears held input and
pauses without secretly advancing the simulation. Focus regain never resumes.
In live play, the first naturally consumed tick after explicit resume is neutral;
a fresh, non-repeat key press after that boundary is needed. Replay viewing
consumes the recorded inputs unchanged. Synthetic/repeated presses cannot
re-arm controls. The window title reports pause/win/control instructions and coordinate-reachability
warnings for authored Delivery scenes. Whole-unit movement preserves fractional
coordinates: a goal can be unreachable now, after the existing origin restart,
or both. The registered project presenter shows the same distinction. These
read-only warnings do not reject scenes, snap positions or change game rules.

`--record /absolute/new.orrp` saves the actual input recording on normal window
close. `--replay /absolute/existing.orrp` opens a read-only viewer. These options
are mutually exclusive. `--observe /absolute/new.ndjson` is a bounded, read-only
post-presentation diagnostic stream, not an input/control interface. Output files
must be new and outside the executable/bundle directory. Recordings are limited
to 4 MiB and 36,000 ticks. Admission requires canonical current engine-writer v5
ORRP, exact game/build/seed/rate/player/input layout, the admitted initial frame,
finite typed inputs, and independently verified keyframes/checksums. No command
or debug edits are accepted. Alternative ORRP encodings remain outside
this starter's policy, without changing the engine's raw replay format. Full
scene/input descriptors are bound by the admitted compiled game and bundle, not
embedded or authenticated by raw ORRP alone.

The `bundle` feature (Linux or Windows, x86-64) packages one already-trusted concrete runtime,
one admitted scene, a fixed launcher and a deterministic receipt. The selected
runtime must be compiled with `ORR_STATIC_STANDALONE_BUILD_SHA` set to the exact
reviewed 40-hex source revision. `--provenance` fails when that stamp is absent or
malformed; `--identity --scene PATH` queries full admission without a window.
`--reachability --scene PATH` separately reports coordinate analysis without a
window; it cannot be combined with identity, provenance, replay, record or observe.
The report does not guarantee completion within recording/trace budgets. Games
without this analysis report `supported: false`, not successful reachability.
Inputs must be regular single-link files; copy a Cargo-produced hard-linked
executable into a fresh staging path before packaging. The packager requires matching source stamp and executable SHA-256, then runs
bounded identity/provenance checks before no-clobber publication. It also puts a
`licenses` folder in the bundle with the license texts of the engine, of every crate
the project may link on this target (all features) and of the Rust standard library.
Leave it in place when you share the game. The packager runs `cargo metadata --locked`
and `rustc` for this, so it needs the project's `Cargo.toml` where it was compiled, an
up-to-date `Cargo.lock` and downloaded crates (`cargo fetch`); otherwise it publishes nothing. A supplied
hash/stamp is a mix-up guard, not authentication of arbitrary executable code.
For Delivery, `bundle.json` includes optional `reachability` analysis of its exact
admitted scene, separate from immutable identity. This is exporter analysis, not
a runtime play test; fractional scenes still export. The fixed launcher is
unchanged. Query a relocated bundle directly with
`bin/standalone --reachability --scene scene/game.scene.yaml` from its directory.

```sh
cargo run -p orr_static_starter --no-default-features --features bundle --bin bundle -- delivery --runtime /absolute/delivery-player --runtime-sha256 HEX64 --scene /absolute/delivery.scene.yaml --output /absolute/new-bundle --source-sha HEX40 --trusted-runtime
/absolute/new-bundle/run-game --record /absolute/new-recording.orrp
```

This is one Linux x86-64 target, not a fully static or universal Linux export.
The system ELF loader, glibc, display server and compatible graphics driver are
runtime prerequisites. A relocated source-hidden launch and actual X11 input /
framebuffer evidence are separate required native gates. CPU controller tests,
compilation or identity queries alone do not establish successful presentation,
source-hidden delivery, physical keyboard hardware or physical GPU acceptance.

### Windows

A game project made with `orr new` needs none of this: run `orr pack` (`orr help pack`). The steps
below are for this starter, whose bundle also records a source commit and runtime hash.

Build the player with a static C runtime, stage a fresh copy (Cargo output is hard
linked and is refused), then pack it. In PowerShell from the repository root:

```powershell
$env:ORR_STATIC_STANDALONE_BUILD_SHA = git rev-parse HEAD
$env:RUSTFLAGS = "-C target-feature=+crt-static"
cargo build --release -p orr_static_starter --no-default-features --features standalone --bin delivery-player
Remove-Item Env:RUSTFLAGS
New-Item -ItemType Directory C:\Games\stage
Copy-Item target\release\delivery-player.exe C:\Games\stage\
$hash = (Get-FileHash C:\Games\stage\delivery-player.exe -Algorithm SHA256).Hash.ToLower()
cargo run --release -p orr_static_starter --no-default-features --features bundle --bin bundle -- delivery --runtime C:\Games\stage\delivery-player.exe --runtime-sha256 $hash --scene examples\static-game-starter\scenes\delivery.scene.yaml --output C:\Games\MyGame --source-sha $env:ORR_STATIC_STANDALONE_BUILD_SHA --trusted-runtime
```

Give the whole `MyGame` folder to the player, who double-clicks `run-game.cmd`.
It needs a Direct3D 12 or Vulkan graphics driver. Without `crt-static` the player
also needs `VCRUNTIME140.dll`, and the packer warns about that.

Differences from the Linux bundle:

- `run-game.cmd` accepts no arguments. For `--record` or `--observe` run `bin\standalone.exe --scene scene\game.scene.yaml` directly.
- The target is `x86_64-pc-windows-msvc`, the runtime is admitted by its PE header, and file modes in `bundle.json` are 0.
- Links, junctions, hard-linked inputs and names that Win32 rewrites (trailing dot or space) are refused. The output must be on a drive letter, not a UNC path.
- There is no directory sync, so a power loss right after publication is not covered.
