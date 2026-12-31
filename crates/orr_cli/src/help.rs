//! `orr help` and `orr <command> --help`.

const OVERVIEW: &str = "orr: command line for a running Orrery host (editor with --erp, or orr_remote_host)

usage: orr [--erp URL] [--token T] [--json] <command> [args]

Start (no host needed)
  new <folder>                 create a small standalone game project
  pack [<project folder>]      build a game project into a folder to give to players
  hull <model> --out <file>    make a convex hull collider from a glTF model

Look
  status                       host, game, mode, tick, checksum, unsaved changes, proposals, clients
  scene                        entities (GUID, name, components) and singletons
  get <entity> [Comp[.path]]   component values, exact decimals
  schema [type] | --types | --input   the value schema of the game's types or player input

Change
  set <entity> Comp.path=value...   edit fields (one undo entry)
  sset Singleton.path=value...     edit scene-wide settings (one undo entry)
  spawn | despawn | rename | add | remove
  apply <label> <ops...> --check <rule>   propose, verify, accept if it passes (recommended)
  propose | verify | accept | reject | proposals | diff      the same, step by step
  history | undo | redo

Other
  gameplay describe|control|act|capture  registered game contract, lifecycle, semantic action
  sim start|stop|input|play|pause|step|seek|speed|state
  activity [-f]                what agents did on the host (a live feed with -f)
  profile [--ticks N] [--off]  time of each simulation system of the play session
  save [--write]               scene YAML, or write the host's scene file
  load <file> [--discard-unsaved]   open a scene file in the host (refused over unsaved edits)
  agents-md                    the guide for AI agents, generated from the host
  help [command]

Connection: --erp URL or $ORR_ERP (default ws://127.0.0.1:7777); --token T or $ORR_ERP_TOKEN
(no token = a host started with --dev-no-auth). --json prints the raw structured result.
No host yet:  orr_editor --erp 127.0.0.1:7777 --erp-dev      or headless:  orr_remote_host --dev-no-auth
Exit codes: 0 ok, 1 command failed, 2 usage error, 3 cannot connect or authenticate, 4 checks failed.
Entities are GUIDs (e_0000000e) or display names; component names may be short (Body.pos) when unambiguous.
Values are JSON when they parse (pos=[6,18], angle=0.5), else bare strings (kind=dynamic).";

/// (name, usage line, help text)
const COMMANDS: &[(&str, &str, &str)] = &[
    (
        "new",
        "orr new <folder> [--template 2d|3d|coop] [--name <crate-name>] [--engine <repo path>]",
        "orr new <folder> [--template 2d|3d|coop] [--name <crate-name>] [--engine <repo path>]

Creates a small playable game project that builds on the engine's orr_app. No host is needed.
The folder must be new or empty; nothing is overwritten.
  --template T   2d (default): move a square and collect coins; 3d: roll a ball with physics;
                 coop: two players, on one screen or in two windows over the network
  --name NAME    crate name (default: the folder name; needed when that is not a valid crate name)
  --engine PATH  the engine repository (default: found from where orr is, then from the current folder)

Files: Cargo.toml, Cargo.lock (copied from the engine), src/main.rs, src/tests.rs, scenes/level.scene.yaml,
assets/icon.png (the icon of the window), assets/pickup.wav, assets/theme.ogg (the music),
assets/player.png and assets/coin.png (the pictures of the 2d game), .gitignore, README.md.
Then, inside the folder: cargo run --profile iterate; cargo test --profile iterate for the rules; orr pack to share it

Examples:
  orr new C:\\Games\\my_game
  orr new C:\\Games\\my_3d_game --template 3d
  orr new C:\\Games\\our_game --template coop
  orr new \"C:\\Games\\My Game\" --name my_game",
    ),
    (
        "pack",
        "orr pack [<project folder>] [--out <folder>] [--zip]",
        "orr pack [<project folder>] [--out <folder>] [--zip]

Builds a game project (a package that depends on orr_app) in release and writes a new folder
with the program and the project's `assets` and `scenes` folders. No host is needed.
  <project folder>  default: the current folder
  --out FOLDER      default: <project>/dist/<program name>; an existing path is refused
  --zip             also write <folder>.zip next to the folder: one file to send or upload

Give the whole folder to the player, who double-clicks the program. Put every file the game reads
while it runs under `assets` or `scenes`, and open it relative to the program's folder, as
`data_file` in an `orr new` project does. Nothing else of the project is copied.

The ZIP file holds the same files inside one folder, and the program can still be run after a player
unpacks it on Linux. Players must unpack it first: a game started inside the ZIP window of Windows does
not find its data. The same files give the same bytes. Empty folders are
left out. The limits are 4 GB and 65,534 files.

The folder `licenses` holds the license texts of the engine, of every crate in the program and of the
Rust standard library. Most of these licenses require that players get them, so leave it in place.
A warning names a crate without a license text. Licenses of your own files under `assets` are yours to
add. The engine's license (PolyForm Noncommercial) allows only noncommercial use.

Windows: an x86-64 MSVC build with a static C runtime, so the player needs neither Rust nor the
Visual C++ runtime, only a Direct3D 12 or Vulkan graphics driver. It is built under
target/x86_64-pc-windows-msvc, apart from `cargo run`: the first pack compiles everything, the next
ones only what changed.

`assets/icon.png` (a square PNG of at most 1024x1024 pixels, best 256x256) also becomes the icon of the
Windows program in Explorer. A warning says why when it cannot: the picture is not such a PNG, or the
program already has Windows resources from a build script. Explorer may show an older icon of the same
path for a while.

The properties of the Windows program (Details) and the task manager show the `version` of Cargo.toml
and these optional texts of it, each one line of at most 255 characters:
  [package.metadata.orrery]
  title = \"My Game\"        (default: the program name)
  company = \"My Studio\"
  copyright = \"Copyright 2026 My Studio\"

The packed game opens without a console window (`cargo run` keeps its console). If an orr_app game
fails to start or panics, a message box shows why. Started from a terminal, its text goes to that
terminal, but the shell does not wait for it: the prompt returns at once and the text follows it.
`start /wait` (cmd) or `Start-Process -Wait` waits.

Folders of this PC (home, cargo home, project, engine, build folder) are replaced in the program,
so panic messages do not carry your user name. A path a crate takes from env!() is not replaced.

RUSTFLAGS and cargo config apply, and pack adds its flags to them; without RUSTFLAGS they become
target flags, which makes cargo skip a `[build] rustflags` config entry. Put such flags in
RUSTFLAGS or under [target.x86_64-pc-windows-msvc].
Linux: the same command with a normal release build, which replaces the `cargo run --release`
one. The player needs the same or a newer glibc, the libraries libasound.so.2, libudev.so.1 and, on
X11, libxkbcommon-x11.so.0 (most desktops have them), and a Vulkan driver. Started without a terminal,
a failing orr_app game shows why in a dialog, if zenity, kdialog or notify-send is installed.

--json prints {\"folder\", \"program\", \"files\", \"bytes\"}, and \"zip\" with --zip; cargo's progress and errors go to stderr.

Examples:
  orr pack
  orr pack --zip
  orr pack C:\\Games\\my_game --out \"C:\\Games\\My Game\"",
    ),
    (
        "hull",
        "orr hull <model.gltf|.glb> --out <file> [--scale N] [--faces N]",
        "orr hull <model.gltf|.glb> --out <file> [--scale N] [--faces N]

Makes a convex hull collider file from a model. No host is needed.
The game loads it with Hull::from_file_bytes(include_bytes!(..)); see docs/physics3d-convex-hull.md.
  --out FILE  the hull file to write; an existing file is never overwritten
  --scale N   multiply the model by N (default 1)
  --faces N   the most faces the hull may have, 8 to 64 (default 32); more faces cost more per tick

Takes the positions of all mesh nodes in the rest pose. Materials, textures and images are not
read (crates/orr_model/README.md says which files are accepted). A model with too many corners is
reduced; the output prints the largest distance from a model point to the hull, and a note for
anything that changed how the shape was read.

Examples:
  orr hull crate.glb --out assets/crate.hull
  orr hull \"models/big rock.gltf\" --out rock.hull --scale 0.01",
    ),
    (
        "gameplay",
        "orr gameplay describe [intent] | control play|pause|step|stop | act <intent> | capture --out PATH",
        "orr gameplay describe [intent] [--timeout-ms N]
orr gameplay control play|pause|step|stop [--timeout-ms N]
orr gameplay act <intent> [--payload JSON] [--player N] [--timeout-ms N]
orr gameplay capture --out PATH [--max-width N] [--max-height N] [--timeout-ms N]

Describe is read-only: lists intent IDs or the requested payload schema and current state.
Control uses the paired editor lifecycle (not sim.*): mutate once then observe target state.
Step advances one tick and requires paused Play. Queued is not success; exit 0 means
observed target state without error/pending cleanup, not exclusive causal proof.
No automatic retries/reconnects. Lifecycle commands need read and sim_control;
describe needs only read. Describe intentionally includes the registered contract/schema.

Perform one semantic action in an already running registered game. Uses one connection:
describe readiness, claim once, fresh describe, submit once, read-only status polling,
verify consumed + neutral receipts, release once and verify release.
No automatic Play/Stop, capture, mutation retry or reconnect. Completion is consumption,
not game victory. A timeout, rejected/uncertain result or failed release exits nonzero.
The host cleans up a disconnected controller; errors do not trigger another mutation.
Output (including --json) excludes lease, scope, payload and host error text.

--payload JSON     intent payload (default {}, maximum 64 KiB); may appear in process lists
--player N         player slot 0..15, additionally bounded by the host (default 0)
--timeout-ms N     whole operation deadline including connection/auth, 100..60000 (default 10000)
The global --timeout does not override this command's bounded deadline.
Prefer ORR_ERP_TOKEN to --token. Act/control require read and sim_control; describe/capture require read.
Capture saves one bounded PNG locally without replacing any path, after game/build
identity and PNG validation. It requires read and an available editor framebuffer.
No force, automatic retry or reconnect. State queries and capture are not atomic.
PNG saving may succeed before stdout fails; use a new destination, not a blind retry.
See docs/gameplay-cli.md for acceptance and limitations.",
    ),
    (
        "status",
        "orr status",
        "orr status

Host, game, build id, mode (edit or play), tick, checksum, unsaved changes, open proposals, history and connected clients.
Start here to see that the host is there and what state it is in.

Example:
  orr status
  orr status --json",
    ),
    (
        "scene",
        "orr scene [--components] [--filter <text>] [--has <Type>] [--limit N] [--offset N]",
        "orr scene [--components] [--filter <text>] [--has <Type>] [--limit N] [--offset N]

Lists the entities (GUID, display name, component types) and the singletons.
  --components    also print every component value
  --filter TEXT   only entities whose name contains TEXT
  --has TYPE      only entities that have this component (short names work)
  --limit/--offset  page through a big scene (default limit 200)

Examples:
  orr scene --filter body_0
  orr scene --has Body --components --limit 5",
    ),
    (
        "get",
        "orr get <entity|name|@Singleton> [Component[.path]] [--proposal pN]",
        "orr get <entity|name|@Singleton> [Component[.path]] [--proposal pN]

Reads component values in the scene format (fixed-point numbers as exact decimals, vectors as [x, y]).
The entity is a GUID or an exact display name (ambiguous names list the matches). `@Scene` reads a singleton.
--proposal pN reads the entity as it would be after that proposal is accepted.

Examples:
  orr get body_05
  orr get body_05 Body.pos
  orr get e_0000000e orr_physics::Body
  orr get @Scene",
    ),
    (
        "schema",
        "orr schema [type] | --types | --input",
        "orr schema [type] | --types | --input

The JSON Schema of the game's component and singleton types: fields, ranges, docs.
--types lists just the type names and one-line docs. With a type name (short names work) it prints that type only.
--input prints the structured player-input schema and value format when the host supports it.
Choose one type name, --types, or --input. Input fields are game-specific; discover them before using sim input.

Examples:
  orr schema --types
  orr schema Body
  orr schema --input",
    ),
    (
        "set",
        "orr set <entity> <Component.path>=<value> [...more]",
        "orr set <entity> <Component.path>=<value> [<Component.path>=<value>...]

Direct edit of one or more fields; all assignments together are ONE undo entry (agent origin).
Values are JSON when they parse, else bare strings or decimals. Short component names work when unambiguous.
For anything bigger than a small edit use `orr apply`, which verifies before it changes the scene.

Examples:
  orr set body_05 Body.pos=[6,18]
  orr set hero orr_physics::Body.kind=dynamic Body.angle=0.5
  orr set e_0000000e Body.vel=[0,0]",
    ),
    (
        "sset",
        "orr sset <Singleton.path>=<value> [...more]",
        "orr sset <Singleton.path>=<value> [<Singleton.path>=<value>...]

Directly edit reflected scene-wide settings; all assignments are one undo entry.
Use singleton names without @ (the @ prefix belongs to get). Discover names and
fields with `orr schema --types`, `orr schema <type>` and `orr get @Singleton`.
Short names work only when unambiguous. Nested paths use the host's field syntax.
Requires read and scene_edit, Edit mode, and a host that admits the changes.
A rejected assignment rolls back the batch. No automatic retry or save.
For changes needing replay checks use `orr apply <label> sset ... --check <rule>`.

Examples:
  orr sset Scene.spawn_batch=3 Scene.height=42.5
  orr sset CoopDefense::Campaign.last_wave=3 --json
  orr undo
  orr save --write",
    ),
    (
        "spawn",
        "orr spawn [--name <name>] [Component=<json>...]",
        "orr spawn [--name <name>] [Component=<json>...]

Creates an entity with the given whole components; prints its new GUID.

Example:
  orr spawn --name crate 'Body={\"pos\":[0,20],\"kind\":\"dynamic\"}'",
    ),
    ("despawn", "orr despawn <entity>", "orr despawn <entity>\n\nDeletes an entity (refused while another entity points at it).\n\nExample:\n  orr despawn crate"),
    ("rename", "orr rename <entity> <name>", "orr rename <entity> <name>\n\nSets the display name.\n\nExample:\n  orr rename body_05 hero"),
    (
        "add",
        "orr add <entity> <Component> [json]",
        "orr add <entity> <Component> [json]\n\nAdds a component (the type default when no value is given).\n\nExample:\n  orr add hero PaddleTag",
    ),
    ("remove", "orr remove <entity> <Component>", "orr remove <entity> <Component>\n\nRemoves a component.\n\nExample:\n  orr remove hero PaddleTag"),
    (
        "propose",
        "orr propose <label> <ops...> | --ops-file ops.json | -",
        "orr propose <label> <ops...> | --ops-file ops.json | -

Stages edits as a PROPOSAL on a private copy: the scene is not changed. Prints the id, a summary and the diff.
Then `orr verify <id> --check ...` and `orr accept <id>` (or `orr reject <id>`); `orr apply` does all of it in one step.

Op syntax:
  set <entity> <Comp.path>=<value>...   sset <Singleton.path>=<value>...
  rename <entity> <name>   despawn <entity>   add <entity> <Comp> [json]   remove <entity> <Comp>
  spawn [--name n] [Comp=<json>...]
  or a JSON op list from --ops-file or stdin (`-`).

Examples:
  orr propose \"lift hero\" set hero Body.pos=[6,18] rename body_05 hero
  echo '[{\"op\":\"despawn\",\"entity\":\"e_0000000e\"}]' | orr propose \"drop it\" -",
    ),
    (
        "verify",
        "orr verify [<proposal>] [--bot N | --idle N | --last-play | --replay f.orrp] [--seed S] [--sample-every N] [--check <rule>]...",
        "orr verify [<proposal>] [--bot N | --idle N | --last-play | --replay f.orrp] [--seed S] [--sample-every N] [--check <rule>]...

Replays the scene without and with the proposal, deterministically, on the same inputs, and compares checksums and metrics.
Without a proposal it runs the scene alone (baseline metrics: use them to choose thresholds).
Prints pass or fail per check with the reason, and the metrics that changed. Exit 4 if a check fails.

Checks: <metric>[.start|final|min|max|delta] <|<=|==|!=|>=|> <number>, `base:` prefix for the run without the change,
no_divergence, no_divergence_before <tick>, recording_matches.
Inputs: --bot N ticks of scripted players (default 300; --seed S, --players P), --idle N, --last-play, --replay file.
Metrics: --sample-every N samples every N ticks relative to the start, plus start/end (default 60; 0 endpoints only; 1 every tick boundary).
min/max cover sampled values only. For transient assertions use --sample-every 1; events entirely within a tick are not covered.
Checksum divergence and recording checks still compare every tick available, regardless of metric sampling.

Examples:
  orr verify
  orr verify p1 --check \"lost_bodies.max == 0\" --check \"mean_height >= 2.5\"
  orr verify p1 --idle 600 --check no_divergence_before 1
  orr verify --last-play --sample-every 1 --check \"bullets.max == 0\"",
    ),
    (
        "accept",
        "orr accept <proposal>",
        "orr accept <proposal>\n\nApplies a proposal as ONE undoable history entry. Needs the `approve` capability. Conflict: nothing changes.\n\nExample:\n  orr accept p1",
    ),
    ("reject", "orr reject <proposal>", "orr reject <proposal>\n\nDiscards a proposal; the scene is untouched.\n\nExample:\n  orr reject p1"),
    ("proposals", "orr proposals [<proposal>]", "orr proposals [<proposal>]\n\nLists open proposals (people at the editor make them too), or shows one in full.\n\nExample:\n  orr proposals"),
    ("diff", "orr diff <proposal>", "orr diff <proposal>\n\nThe changes a proposal would make, and the diff of the scene text.\n\nExample:\n  orr diff p1"),
    (
        "apply",
        "orr apply <label> <ops...> [--check <rule>]... [--bot N | --idle N | --last-play | --replay f] [--sample-every N] [--keep]",
        "orr apply <label> <ops...> [--check <rule>]... [--bot N | --idle N | --last-play | --replay f] [--seed S] [--sample-every N] [--keep]

The one-shot workflow: propose, verify with the given checks, accept if all pass; otherwise reject and exit 4 with the report.
Default check when none is given: `lost_bodies.max == 0`, if the game reports that metric (otherwise no check).
--keep leaves a failed proposal open instead of rejecting it. Ops: see `orr propose`; --ops-file f.json or `-` for a JSON list.
The accepted change is one history entry; `orr undo` takes it back.
--sample-every N: metric samples every N ticks plus start/end (default 60; 0 endpoints only; 1 every tick boundary).
min/max cover sampled values only. Use --sample-every 1 for transient assertions; events entirely within a tick are not covered.

Examples:
  orr apply \"lift hero\" set hero Body.pos=[6,18] --check \"lost_bodies.max == 0\"
  orr apply \"drop crate\" despawn crate --check \"entities.final == 48\" --bot 600
  orr apply \"heavier\" set body_05 Body.mass=4 --keep",
    ),
    ("history", "orr history [-n N]", "orr history [-n N]\n\nThe undo history, oldest first: id, label, who made it (user or agent:<name>), ops, undone. -n N: only the last N.\n\nExample:\n  orr history -n 5"),
    ("undo", "orr undo", "orr undo\n\nTakes back the last history entry (a whole proposal or edit at once), whoever made it. Not while a play session runs."),
    ("redo", "orr redo", "orr redo\n\nRepeats the last undone entry."),
    (
        "sim",
        "orr sim start [--players N] | stop [--replay-out path [--force]] | input --player N <json> | play | pause | step [N] | seek <tick> | speed <x> | state",
        "orr sim start [--players N] | stop [--replay-out path [--force]] | input --player N <json> | play | pause | step [N] | seek <tick> | speed <x> | state

Drives a play session (a copy of the scene; the scene document is untouched).
  start   begin paused     step N   run N ticks now (default 1; starts a paused session if none)   seek T   go to a recorded tick
  play / pause   run by the wall clock or not      speed X   wall-clock speed, e.g. 0.5 or 2
  stop    end it; the recording stays for `orr verify --last-play`     state   mode, tick, checksum
  stop --replay-out PATH   also write the recording to this CLI's exact local path (not the host filesystem)
  --force                 allow replacing that path; only with stop --replay-out
  input --player N JSON   set a complete structured input object, using `orr schema --input`

Input needs an active session and host support. Exact decimal JSON is forwarded without float conversion.
Input stays held for subsequent ticks until replaced; send the schema's neutral value to release it. It does not step.
Replay export refuses an existing path before stopping play unless --force is supplied.
Bytes are staged beside the destination, then committed without partial replacement; --force replaces the path itself, not a symlink target.
A path created during export is also protected without --force, but play may already have stopped.
No directory is created automatically. Export is not a crash-durability guarantee.

Examples:
  orr sim start
  orr sim step 60
  orr sim seek 30
  orr sim state
  orr sim stop --replay-out session.orrp
  orr verify --replay session.orrp --check recording_matches",
    ),
    (
        "activity",
        "orr activity [--since <seq>] [--reads] [-n N] [-f]",
        "orr activity [--since <seq>] [--reads] [-n N] [-f|--follow]

The host's activity feed: what every client's requests did, one line each, with old and new values of field writes.
  --since SEQ   only entries after this sequence number   --reads   also read-only requests   -n N   the newest N (default 50)
  -f / --follow   stream new entries until Ctrl-C (watch what an agent does, like the editor's Activity tab)

Examples:
  orr activity
  orr activity -f --reads",
    ),
    (
        "profile",
        "orr profile [--ticks N] [--off]",
        "orr profile [--ticks N] [--off]

Switches profiling on, waits for ticks while the play session runs, and prints the time of
each simulation system, slowest average first. The host keeps the last 120 ticks and stays
on until `orr profile --off`. Without a measured tick it says what to do.
  --ticks N   wait for N ticks, 1..120 (default 120)
  --off       switch profiling off

Examples:
  orr sim start
  orr sim play
  orr profile
See docs/profiler.md for what is measured.",
    ),
    (
        "save",
        "orr save [--write [--as <level>] [--overwrite]]",
        "orr save [--write [--as <level>] [--overwrite]]\n\nPrints the scene as YAML. With --write the host writes its scene file and marks the document saved (needs scene_edit).\nRefused (exit 1, nothing is written) after a load of a scene the file does not hold:\nload the file again, or add --overwrite to replace it.\n--as writes another level in the folder of the scene file and goes on with it (a running game of your own,\non this machine). A level that exists needs --overwrite.\n\nExamples:\n  orr save > backup.scene.yaml\n  orr save --write\n  orr save --write --overwrite\n  orr save --write --as level2",
    ),
    (
        "load",
        "orr load <file> [--discard-unsaved]",
        "orr load <file> [--discard-unsaved]

Replaces the host's scene with a scene file and clears the undo history (needs scene_edit, edit mode).
The file becomes the host's scene file if the host lets clients choose one (the editor does).
Refused (exit 1, nothing changes) while the scene has unsaved edits or open proposals, yours or
another client's: save or decide on them first, or repeat with --discard-unsaved to lose them.
If the host keeps its own scene file and it differs, `orr save --write` then needs --overwrite.

Examples:
  orr load levels/two.scene.yaml
  orr load levels/two.scene.yaml --discard-unsaved",
    ),
    ("agents-md", "orr agents-md", "orr agents-md\n\nPrints the guide for AI agents, generated from this host (engine version, build id, types, metrics, check grammar).\n\nExample:\n  orr agents-md > AGENTS.md"),
];

/// The overview printed by `orr help`.
pub fn overview() -> &'static str {
    OVERVIEW
}

/// The help of one command, with the shared op and check notes where they apply.
pub fn command(name: &str) -> Option<&'static str> {
    COMMANDS.iter().find(|(n, _, _)| *n == name).map(|(_, _, t)| *t)
}

/// The one-line usage of a command.
pub fn usage_line(name: &str) -> Option<&'static str> {
    COMMANDS.iter().find(|(n, _, _)| *n == name).map(|(_, u, _)| *u)
}
