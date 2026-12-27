//! The method table: one place for names, capabilities and parameter docs.
//! `rpc.discover` prints it and the dispatcher enforces it.

use serde_json::{json, Value as J};

use crate::caps::{Cap, Caps};

/// One parameter of a method.
pub struct ParamDoc {
    /// Parameter name (a key of the `params` object).
    pub name: &'static str,
    /// Type in words.
    pub ty: &'static str,
    /// True if the call fails without it.
    pub required: bool,
    /// What it does.
    pub doc: &'static str,
}

/// One method.
pub struct MethodDoc {
    /// Namespaced name (`world.patch`).
    pub name: &'static str,
    /// Capability the caller's token needs; `None` = any authenticated client.
    pub cap: Option<Cap>,
    /// One line.
    pub summary: &'static str,
    /// Parameters (`params` is an object).
    pub params: &'static [ParamDoc],
    /// The `result` in words.
    pub result: &'static str,
}

const fn p(name: &'static str, ty: &'static str, required: bool, doc: &'static str) -> ParamDoc {
    ParamDoc {
        name,
        ty,
        required,
        doc,
    }
}

const ENTITY: ParamDoc = p(
    "entity",
    "string",
    true,
    "GUID `e_7f3a91c2`, or a frame handle `12v0` (for entities created during play)",
);
const COMPONENT: ParamDoc = p(
    "component",
    "string",
    true,
    "registered component type name, e.g. `orr_physics::Body`",
);
const PATH: ParamDoc = p(
    "path",
    "string",
    false,
    "field path like `pos.x` or `shape.half_extents`; empty or missing = the whole value",
);
const VALUE: ParamDoc = p(
    "value",
    "json",
    true,
    "the value in the format of `registry.schema` (fixed-point numbers as exact decimals)",
);

const PROPOSAL: ParamDoc = p(
    "id",
    "string",
    true,
    "proposal id `p1` (from proposal.begin)",
);
const OPS: ParamDoc = p(
    "ops",
    "object[]",
    true,
    "edits, each `{ op, ... }` with the params of the world.* method: `patch` {entity, component, path?, value}, `insert` {entity, component, value?}, `remove` {entity, component}, `spawn` {name?, guid?, components?}, `despawn` {entity}, `rename` {entity, name}, `singleton.patch` {name, path?, value}",
);
const INPUTS: ParamDoc = p(
    "inputs",
    "object",
    true,
    "what to run: `{kind:\"last_play\"}` (recording of the last stopped play session), `{kind:\"replay\", base64}` (a .orrp), `{kind:\"bot\", ticks, seed?, players?}` (scripted players), `{kind:\"idle\", ticks, players?}` (default inputs)",
);
const TICKS: ParamDoc = p(
    "ticks",
    "integer",
    false,
    "run at most this many ticks (of a recording)",
);
const CHECKS: ParamDoc = p(
    "checks",
    "string[]",
    false,
    "rules judged on the report, e.g. `lost_bodies.max == 0`, `mean_height >= 2.5`, `base:dynamic_bodies.final == 40`, `kinetic_energy.delta <= 10`, `no_divergence`, `no_divergence_before 300`, `recording_matches` (metric.stat with stat = start|final|min|max|delta; no stat = final; `base:` = the base run)",
);
const SAMPLE_EVERY: ParamDoc = p(
    "sample_every",
    "integer",
    false,
    "sample metrics and checksums every this many ticks (default 60; 0 = only start and end)",
);
const SERIES: ParamDoc = p(
    "series",
    "bool",
    false,
    "also return every sampled value of each metric (default false)",
);

/// Every method, in the order `rpc.discover` lists them.
pub static METHODS: &[MethodDoc] = &[
    MethodDoc { name: "rpc.discover", cap: None, summary: "List the methods with their parameters and required capabilities, and the value format.", params: &[], result: "{ erp_version, methods, value_format, you }" },
    MethodDoc { name: "registry.input", cap: Some(Cap::Read), summary: "The host's opt-in structured input JSON Schema; unavailable when no adapter is installed.", params: &[], result: "{ schema, value_format }" },
    MethodDoc { name: "editor.gameplay.describe", cap: Some(Cap::Read), summary: "Read the paired editor intent IDs or one intent payload schema. Closed parameter object.", params: &[p("binding", "string", false, "paired-editor binding from describe"), p("connection", "string", false, "this ERP connection fence from describe; discard after reconnect"), p("intent", "string", false, "bounded registered intent ID"), p("timeout_ms", "integer", false, "50..5000 milliseconds; default 5000; timeout is not rollback")], result: "bounded paired editor result with binding/connection; control queued and submit pending are not completion" },
    MethodDoc { name: "editor.gameplay.control", cap: Some(Cap::SimControl), summary: "Queue a closed control through the same editor lifecycle and command core. Closed parameter object.", params: &[p("binding", "string", true, "paired-editor binding from describe"), p("connection", "string", true, "this ERP connection fence from describe; discard after reconnect"), p("scope", "string", true, "opaque current describe scope; mutations reject stale scope"), p("request_key", "string", true, "increasing nonzero decimal u64 per connection; exact retries do not execute twice"), p("action", "string", true, "play, pause, step, stop, claim, or release"), p("player", "integer", false, "only claim accepts this field; 0..15, default zero"), p("n", "integer", false, "only step accepts this field; 1..60, default one"), p("timeout_ms", "integer", false, "50..5000 milliseconds; default 5000; timeout is not rollback")], result: "bounded paired editor result with binding/connection; control queued and submit pending are not completion" },
    MethodDoc { name: "editor.gameplay.submit", cap: Some(Cap::SimControl), summary: "Submit a typed semantic intent; admission is not consumption. Closed parameter object.", params: &[p("binding", "string", true, "paired-editor binding from describe"), p("connection", "string", true, "this ERP connection fence from describe; discard after reconnect"), p("scope", "string", true, "opaque current describe scope; mutations reject stale scope"), p("request_key", "string", true, "increasing nonzero decimal u64 per connection; exact retries do not execute twice"), p("intent", "string", true, "bounded registered intent ID"), p("payload", "JSON", true, "typed intent payload; maximum 64 KiB"), p("timeout_ms", "integer", false, "50..5000 milliseconds; default 5000; timeout is not rollback")], result: "bounded paired editor result with binding/connection; control queued and submit pending are not completion" },
    MethodDoc { name: "editor.gameplay.status", cap: Some(Cap::Read), summary: "Read only the original caller command outcome. Closed parameter object.", params: &[p("binding", "string", true, "paired-editor binding from describe"), p("connection", "string", true, "this ERP connection fence from describe; discard after reconnect"), p("command_id", "string", true, "nonzero decimal command ID owned by this connection"), p("timeout_ms", "integer", false, "50..5000 milliseconds; default 5000; timeout is not rollback")], result: "bounded paired editor result with binding/connection; control queued and submit pending are not completion" },
    MethodDoc { name: "editor.gameplay.cancel", cap: Some(Cap::SimControl), summary: "Cancel only the original caller command; cancellation is not rollback. Closed parameter object.", params: &[p("binding", "string", true, "paired-editor binding from describe"), p("connection", "string", true, "this ERP connection fence from describe; discard after reconnect"), p("scope", "string", true, "opaque current describe scope; mutations reject stale scope"), p("request_key", "string", true, "increasing nonzero decimal u64 per connection; exact retries do not execute twice"), p("command_id", "string", true, "nonzero decimal command ID owned by this connection"), p("timeout_ms", "integer", false, "50..5000 milliseconds; default 5000; timeout is not rollback")], result: "bounded paired editor result with binding/connection; control queued and submit pending are not completion" },
    MethodDoc { name: "editor.work_status", cap: Some(Cap::Read), summary: "Read bounded host-paired editor work observations, not permission to close or a save receipt. Host and editor observations are non-atomic.", params: &[p("max_age_ms", "integer", false, "maximum age of the local snapshot (default 1000, range 1..5000); never waits or refreshes")], result: "{ schema_version, scope, target, availability, observation, consistency, host_scene, editor_local, editor_operations, assessment }" },
    MethodDoc { name: "view.screenshot", cap: Some(Cap::Read), summary: "Capture this local editor's current settled app framebuffer as a bounded PNG.", params: &[p("target", "string", false, "only `app_framebuffer` is supported"), p("timeout_ms", "integer", false, "monotonic admission timeout in milliseconds (default 5000, range 50..5000); expiry is reported at the next service boundary"), p("max_width", "integer", false, "maximum physical framebuffer width (default 2048, max 2048)"), p("max_height", "integer", false, "maximum physical framebuffer height (default 2048, max 2048)")], result: "{ status, source, game, build_id, mode, paused, tick, epoch, checksum, frame_seq, ui_frame, width, height, mime_type, png_base64 }" },
    MethodDoc { name: "registry.schema", cap: Some(Cap::Read), summary: "JSON Schema (draft 2020-12) of the scene format: every component and singleton, whole or one type.", params: &[p("type", "string", false, "one registered type name; missing = the whole scene schema")], result: "{ schema }" },
    MethodDoc { name: "registry.types", cap: Some(Cap::Read), summary: "List the registered component and singleton types.", params: &[], result: "{ types: [{ name, kind, doc }] }" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab.list", cap: Some(Cap::Read), summary: "Read linked Collect instances and document revision.", params: &[], result: "{revision,instances}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab.capture", cap: Some(Cap::Read), summary: "Capture 1..=8 unlinked non-player Collect actors as canonical fragment text; never writes files.", params: &[p("selected","string[]",true,"selected GUIDs")], result: "{text,revision}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab.instantiate", cap: Some(Cap::SceneEdit), summary: "Atomically instantiate linked Collect actors with allocated ordinals; edit mode only.", params: &[p("source","string",true,"inert relative source identity"),p("text","string",true,"bounded source fragment"),p("expected_revision","integer",true,"document revision")], result: "{revision,instances}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab.position", cap: Some(Cap::SceneEdit), summary: "Set an explicit linked Actor position override atomically.", params: &[p("instance","string",true,"instance root GUID"),p("source_guid","string",true,"source GUID"),VALUE,p("expected_revision","integer",true,"document revision")], result: "{revision,instances}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab.revert", cap: Some(Cap::SceneEdit), summary: "Restore a linked Actor source position and clear its override atomically.", params: &[p("instance","string",true,"instance root GUID"),p("source_guid","string",true,"source GUID"),p("expected_revision","integer",true,"document revision")], result: "{revision,instances}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab.update", cap: Some(Cap::SceneEdit), summary: "Explicitly apply owned source bytes to one linked instance, preserving declared position overrides; no filesystem reads.", params: &[p("instance","string",true,"instance root GUID"),p("source","string",true,"same source identity"),p("digest","string",true,"previous canonical source digest"),p("text","string",true,"new source fragment"),p("expected_revision","integer",true,"document revision")], result: "{revision,instances}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab.detach", cap: Some(Cap::SceneEdit), summary: "Detach one linked Collect instance, retaining all actors and current values; no source reads or writes, edit mode only.", params: &[p("instance","string",true,"instance root GUID"),p("expected_revision","integer",true,"document revision")], result: "{revision,instances}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab_instance.list", cap: Some(Cap::Read), summary: "List generic prefab instances with their members and overrides (differences from the prefab).", params: &[], result: "{revision,instances}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab_instance.entity", cap: Some(Cap::Read), summary: "Prefab membership and overrides of one entity.", params: &[p("entity","string",true,"entity GUID")], result: "{revision,member,instance?,source?,overrides?}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab_instance.create", cap: Some(Cap::Read), summary: "Turn a closed selection into prefab text with fragment-local ids. A reference to an entity outside the selection is refused. Never writes files or changes the scene.", params: &[p("selected","string[]",true,"selected GUIDs")], result: "{text,guids,revision}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab_instance.apply_text", cap: Some(Cap::Read), summary: "The prefab text that results from writing one instance's overrides into its prefab. Changes nothing.", params: &[p("entity","string",true,"any member GUID")], result: "{source,text,revision}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab_instance.link", cap: Some(Cap::SceneEdit), summary: "Make existing entities an instance of a prefab text (one undo step, no entity changes). Edit mode only.", params: &[p("source","string",true,"inert relative prefab label"),p("text","string",true,"prefab text"),p("guids","object",true,"prefab id to entity GUID"),p("expected_revision","integer",true,"document revision")], result: "{revision,instances,instance}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab_instance.instantiate", cap: Some(Cap::SceneEdit), summary: "Place a new prefab instance with fresh entity ids and remapped references (one undo step). Edit mode only.", params: &[p("source","string",true,"inert relative prefab label"),p("text","string",true,"prefab text"),p("expected_revision","integer",true,"document revision")], result: "{revision,instances,instance,guids}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab_instance.revert", cap: Some(Cap::SceneEdit), summary: "Restore prefab values: one field or component (component+path) of a member, or the whole instance (entity only). One undo step.", params: &[p("entity","string",true,"member GUID"),p("component","string",false,"component type"),p("path","string",false,"field path; empty = whole component"),p("expected_revision","integer",true,"document revision")], result: "{revision,instances,reverted}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab_instance.update", cap: Some(Cap::SceneEdit), summary: "Update every instance of a prefab label to changed prefab text: non-overridden values follow; overrides stay; conflicts are reported. One undo step.", params: &[p("source","string",true,"prefab label"),p("text","string",true,"new prefab text"),p("expected_revision","integer",true,"document revision")], result: "{revision,instances,report}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab_instance.detach", cap: Some(Cap::SceneEdit), summary: "Remove the prefab link of one instance; all entities and values stay. One undo step.", params: &[p("entity","string",true,"any member GUID"),p("expected_revision","integer",true,"document revision")], result: "{revision,instances,instance}" },
    #[cfg(feature = "linked-prefabs")]
    MethodDoc { name: "prefab_instance.delete", cap: Some(Cap::SceneEdit), summary: "Delete one whole instance: every member entity and the link. Refused while an entity outside the instance or a singleton refers to a member. One undo step. Edit mode only.", params: &[p("entity","string",true,"any member GUID"),p("expected_revision","integer",true,"document revision")], result: "{revision,instances,instance,deleted}" },
    MethodDoc { name: "world.query", cap: Some(Cap::Read), summary: "List entities (of the play frame while playing, else of the scene) with GUID, name and component names.", params: &[p("components", "string[]", false, "keep only entities that have all of these components"), p("name", "string", false, "keep only entities whose name contains this text"), p("values", "bool", false, "also return every component value (default false)"), p("limit", "integer", false, "at most this many entities (default 1000, max 20000)"), p("offset", "integer", false, "skip this many entities")], result: "{ entities: [{ id, guid, handle, name, components, values? }], total, truncated, tick, checksum }" },
    MethodDoc { name: "world.get", cap: Some(Cap::Read), summary: "Read the components of one entity, or one component or one field.", params: &[ENTITY, p("component", "string", false, "one component; missing = all components"), PATH], result: "{ entity, components } or { value }" },
    MethodDoc { name: "world.singleton.get", cap: Some(Cap::Read), summary: "Read one singleton (or a field of it), or all of them.", params: &[p("name", "string", false, "singleton type name; missing = all singletons"), PATH], result: "{ singletons } or { value }" },
    MethodDoc { name: "world.patch", cap: Some(Cap::SceneEdit), summary: "Set one field (or a whole component). While playing it is a recorded debug command and also needs sim_control.", params: &[ENTITY, COMPONENT, PATH, VALUE], result: "{ changed, checksum }" },
    MethodDoc { name: "world.patch_batch", cap: Some(Cap::SceneEdit), summary: "Atomically set the adapter's 2D position field on distinct document GUIDs as one undo entry. Edit mode only; refuses stale checksums and open transactions.", params: &[p("label", "string", true, "nonempty label for the single undo entry"), p("expected_checksum", "string", true, "the current document checksum as 0x plus 16 hex digits"), COMPONENT, p("path", "string", true, "must be `pos` and resolve to Vec2 for this game's existing adapter position descriptor"), p("patches", "object[]", true, "1..=128 objects containing only `{guid, value}`; guid is distinct canonical document GUID and value is the final checked Vec2 position")], result: "{ changed, count, checksum }" },
    MethodDoc { name: "world.patch_many", cap: Some(Cap::SceneEdit), summary: "Set one field of one component type on many entities as one undo entry. Edit mode only. Outside a transaction the batch is atomic; inside the caller's own transaction the edits join it.", params: &[p("label", "string", false, "label for the single undo entry (default: set field on many entities)"), COMPONENT, PATH, p("patches", "object[]", true, "1..=4096 objects containing only `{entity, value}`; entity is a distinct GUID or handle and value is the new value of the field")], result: "{ changed, count, checksum }" },
    MethodDoc { name: "world.insert", cap: Some(Cap::SceneEdit), summary: "Add a component (default value if `value` is missing).", params: &[ENTITY, COMPONENT, p("value", "json", false, "whole component value; struct fields may be left out (they take the type default)")], result: "{ changed, checksum }" },
    MethodDoc { name: "world.remove", cap: Some(Cap::SceneEdit), summary: "Remove a component.", params: &[ENTITY, COMPONENT], result: "{ changed, checksum }" },
    MethodDoc { name: "world.spawn", cap: Some(Cap::SceneEdit), summary: "Create an entity. In edit mode it gets a fresh GUID (or `guid`); while playing it has no GUID and is addressed by handle.", params: &[p("name", "string", false, "display name (edit mode only)"), p("guid", "string", false, "GUID to use (edit mode only)"), p("components", "object", false, "component type name to whole value")], result: "{ guid?, handle?, changed, checksum }" },
    MethodDoc { name: "world.despawn", cap: Some(Cap::SceneEdit), summary: "Delete an entity (refused while another entity points at it, in edit mode).", params: &[ENTITY], result: "{ changed, checksum }" },
    MethodDoc { name: "world.rename", cap: Some(Cap::SceneEdit), summary: "Set or clear the display name (edit mode only).", params: &[ENTITY, p("name", "string|null", true, "new name, or null to clear")], result: "{ changed, checksum }" },
    MethodDoc { name: "world.singleton.patch", cap: Some(Cap::SceneEdit), summary: "Set one field (or all) of a singleton. While playing it is a recorded debug command and also needs sim_control.", params: &[p("name", "string", true, "singleton type name"), PATH, VALUE], result: "{ changed, checksum }" },
    #[cfg(feature = "mesh-mission")]
    MethodDoc { name: "mesh.geometry.reproject", cap: Some(Cap::SceneEdit), summary: "Atomically replace staged mesh geometry and explicitly reproject the existing agent and mission as one undo entry. Matching mission host, Edit mode, current checksum and graph revision required; no open transaction.", params: &[p("expected_checksum", "string", true, "current document checksum: 0x followed by 16 lowercase hex digits"), p("expected_graph_revision", "string", true, "current graph revision: 64 lowercase hex digits"), p("pin", "object", true, "canonical full MeshScenePin for the candidate graph; preserves speed and projects existing start and goal; total request at most 1 MiB")], result: "{ changed, checksum, graph_revision, mission }" },
    MethodDoc { name: "tx.begin", cap: Some(Cap::SceneEdit), summary: "Start a transaction: the edits until `tx.commit` are one undo step. Other clients' edits are refused meanwhile. Rolled back if the connection drops or after the timeout.", params: &[p("label", "string", false, "name of the history entry")], result: "{ ok }" },
    MethodDoc { name: "tx.commit", cap: Some(Cap::SceneEdit), summary: "End the transaction and record it in the history.", params: &[], result: "{ ok, history }" },
    MethodDoc { name: "tx.rollback", cap: Some(Cap::SceneEdit), summary: "End the transaction and take back everything it did.", params: &[], result: "{ ok, checksum }" },
    MethodDoc { name: "history.list", cap: Some(Cap::Read), summary: "The undo history, oldest first, with who made each entry.", params: &[], result: "{ entries: [{ id, label, origin, op_count, undone }], can_undo, can_redo, dirty, in_tx }" },
    MethodDoc { name: "history.undo", cap: Some(Cap::SceneEdit), summary: "Take back the last history entry (a whole transaction at once), whoever made it.", params: &[], result: "{ history, checksum }" },
    MethodDoc { name: "history.redo", cap: Some(Cap::SceneEdit), summary: "Repeat the last undone entry.", params: &[], result: "{ history, checksum }" },
    MethodDoc { name: "scene.save", cap: Some(Cap::Read), summary: "The scene as YAML text. With `write: true` (needs scene_edit) the server also writes its configured scene file and marks the document saved. Refused without `path` or `overwrite` after a load of text the file does not hold.", params: &[p("write", "bool", false, "write the server's scene file (only if it was started with one)"), p("overwrite", "bool", false, "with `write`: replace the scene file even though the loaded scene did not come from it"), p("source", "string", false, "`doc` (default) or `play`: the live play frame turned back into a scene"), p("path", "string", false, "with `write`: write this file instead and make it the scene file (only on a host started with scene paths allowed, like the editor's own; a running game of one's own allows `*.scene.yaml` names in its `sim.state` `scene_folder`, and an existing one only with `overwrite`)")], result: "{ text, checksum, dirty, written? }" },
    MethodDoc { name: "scene.load", cap: Some(Cap::SceneEdit), summary: "Replace the document with scene text. History is cleared. Refused while playing, in a transaction, or over unsaved edits or open proposals without `discard_unsaved`. Text the scene file does not hold leaves the document unsaved.", params: &[p("text", "string", true, "scene YAML (orr.scene/1)"), p("discard_unsaved", "bool", false, "load even though unsaved edits or open proposals are lost"), p("path", "string", false, "the file the text came from: becomes the scene file `scene.save` writes (only on a host started with scene paths allowed, or for a level in the `scene_folder` of `sim.state`)")], result: "{ entities, checksum, discarded_unsaved_edits?, discarded_proposals?, not_from_scene_file? }" },
    MethodDoc { name: "sim.state", cap: Some(Cap::Read), summary: "Mode (edit or play), head and last tick, playing, checksum, branch count.", params: &[], result: "{ mode, playing, head_tick, last_tick, checksum, branches, ... }" },
    MethodDoc { name: "sim.checksum", cap: Some(Cap::Read), summary: "Checksum of a tick of the play session (recorded value), default the live head; the preview frame in edit mode.", params: &[p("tick", "integer", false, "a tick inside the recorded range")], result: "{ tick, checksum }" },
    MethodDoc { name: "sim.start", cap: Some(Cap::SimControl), summary: "Start a play session from the current document (paused unless `run`).", params: &[p("player_count", "integer", false, "players, 1..=16 (default: the server's)"), p("tick_rate", "integer", false, "ticks per second, 1..=1000 (default: the server's)"), p("run", "bool", false, "start playing at once")], result: "sim.state" },
    MethodDoc { name: "sim.stop", cap: Some(Cap::SimControl), summary: "End the play session; the document is untouched.", params: &[p("include_replay", "bool", false, "return the recording (.orrp) as base64")], result: "{ tick, checksum, replay_bytes, replay? }" },
    MethodDoc { name: "sim.play", cap: Some(Cap::SimControl), summary: "Run by the wall clock.", params: &[], result: "sim.state" },
    MethodDoc { name: "sim.pause", cap: Some(Cap::SimControl), summary: "Stop running by the wall clock.", params: &[], result: "sim.state" },
    MethodDoc { name: "sim.step", cap: Some(Cap::SimControl), summary: "Run n ticks now (default 1), playing or not. Limited per call by the server.", params: &[p("n", "integer", false, "ticks to run")], result: "sim.state" },
    MethodDoc { name: "sim.seek", cap: Some(Cap::SimControl), summary: "Go to the state of a recorded tick and pause.", params: &[p("tick", "integer", true, "a tick in first_tick..=last_tick")], result: "sim.state" },
    MethodDoc { name: "sim.branch", cap: Some(Cap::SimControl), summary: "Cut the recorded future after the head; recording goes on from there.", params: &[], result: "sim.state" },
    MethodDoc { name: "sim.speed", cap: Some(Cap::SimControl), summary: "Wall-clock speed in thousandths (1000 = 1x), clamped to 250..=4000.", params: &[p("permille", "integer", true, "speed x 1000")], result: "sim.state" },
    MethodDoc { name: "sim.debug", cap: Some(Cap::SimControl), summary: "A raw byte-level debug command (what the Remote bridge sends): applied at a tick boundary and recorded.", params: &[p("cmd", "string", true, "set_field | set_singleton_field | spawn | despawn | add_component | remove_component"), p("entity", "string", false, "handle `12v0`"), p("component", "integer", false, "component id"), p("singleton", "integer", false, "singleton id"), p("offset", "integer", false, "byte offset"), p("bytes", "string", false, "hex bytes"), p("components", "object[]", false, "for spawn: [{ component, bytes }]")], result: "{ ok }" },
    MethodDoc { name: "sim.profile", cap: Some(Cap::Read), summary: "Wall-clock time of each simulation system of the play session, over the last 120 steps (off until enabled; see docs/profiler.md). Changes neither the scene nor the simulation.", params: &[p("enable", "bool", false, "switch measuring on (clears old samples) or off; missing = only read")], result: "{ enabled, ticks, tick: { last_us, avg_us, p95_us, max_us }, systems: [{ name, last_us, avg_us, p95_us, max_us, share }] in schedule order, recent_tick_us: [..] oldest first }" },
    MethodDoc { name: "session.status", cap: Some(Cap::Read), summary: "Client mode only (`orr_remote_host --join`): state, slot, RTT, input delay, desyncs, head and verified tick, rollbacks and the newest confirmed checksum of the relay client session. `sim.state` answers the same in client mode.", params: &[], result: "{ mode: \"client\", state, playing, slot, player_count, rtt_ms, input_delay, desyncs, head_tick, verified_tick, rollbacks, resim_ticks, last_rollback_from, last_rollback_to, stall_episodes, stalled_ms, repeats, confirmed }" },
    MethodDoc { name: "sim.input_claim", cap: Some(Cap::SimControl), summary: "Claim one held-input slot on opt-in hosts; explicitly replace legacy held input, never steal an active grant.", params: &[p("player", "integer", true, "player slot"), p("replace_held", "bool", true, "must be true; displaced input is not restored")], result: "{ player, grant: string, generation: string, lease_ms, accepted_head_tick } (admission tick, not input consumption)" },
    MethodDoc { name: "sim.input_renew", cap: Some(Cap::SimControl), summary: "Renew this connection's held-input grant for two seconds.", params: &[p("player", "integer", true, "player slot"), p("grant", "string", true, "decimal u64 grant"), p("generation", "string", true, "decimal u64 session generation"), p("sequence", "string", true, "strictly increasing decimal u64, starting at 1")], result: "{ ok, player, grant, generation, sequence, accepted_head_tick } (admission tick only)" },
    MethodDoc { name: "sim.input_release", cap: Some(Cap::SimControl), summary: "Release this connection's matching grant and neutralize only its held slot.", params: &[p("player", "integer", true, "player slot"), p("grant", "string", true, "decimal u64 grant"), p("generation", "string", true, "decimal u64 session generation"), p("sequence", "string", true, "strictly increasing decimal u64")], result: "{ ok, player, grant, generation, sequence, accepted_head_tick } (admission tick only)" },
    MethodDoc { name: "sim.input_value", cap: Some(Cap::SimControl), summary: "Replace a player's held input with a complete reflected value; applied on subsequent live ticks until replaced.", params: &[p("player", "integer", true, "player slot"), p("value", "object", true, "complete input object described by registry.input"), p("grant", "string", false, "managed grant; requires generation and sequence"), p("generation", "string", false, "managed session generation"), p("sequence", "string", false, "strictly increasing managed sequence"), p("command", "object", false, "managed-only optional correlation: closed {id,intent,scene_epoch,play_epoch}; canonical decimal u64 strings (id nonzero), intent 1..96 ASCII alnum/_-:. Not authority or consumption proof")], result: "{ ok }; managed: { ok, player, grant, generation, sequence, accepted_head_tick, command? } (admission tick only; validated correlation echoed exactly)" },
    MethodDoc { name: "sim.input", cap: Some(Cap::SimControl), summary: "Set the held input of a player (raw bytes of the game's Input type).", params: &[p("player", "integer", true, "player slot"), p("input", "string", true, "hex bytes")], result: "{ ok }" },
    MethodDoc { name: "sim.command", cap: Some(Cap::SimControl), summary: "Queue a game command for the next tick (encoded bytes of the game's Command type).", params: &[p("player", "integer", false, "player slot (default 0)"), p("command", "string", true, "hex bytes")], result: "{ ok }" },
    MethodDoc { name: "proposal.begin", cap: Some(Cap::SceneEdit), summary: "Start a proposal: a named set of edits staged on a private copy of the scene, for you to build, look at and verify before anyone accepts it. The scene is untouched. Its history entry will carry your client name.", params: &[p("label", "string", false, "name of the proposal (and of the history entry it becomes)")], result: "{ id, label, origin }" },
    MethodDoc { name: "proposal.apply", cap: Some(Cap::SceneEdit), summary: "Stage edits on a proposal. All or nothing per call: if one op is invalid, none is staged.", params: &[PROPOSAL, OPS], result: "{ id, applied, changed, op_count, spawned: [{ index, guid }], checksum }" },
    MethodDoc { name: "proposal.list", cap: Some(Cap::Read), summary: "The open proposals, oldest first. `stale` = the scene changed since the proposal was begun.", params: &[], result: "{ proposals: [{ id, label, origin, op_count, stale }] }" },
    MethodDoc { name: "proposal.get", cap: Some(Cap::Read), summary: "One proposal: its ops, a unified text diff of the scene, a structured summary, and whether it would accept cleanly now.", params: &[PROPOSAL], result: "{ id, label, origin, stale, op_count, ops, diff, summary, accepts_cleanly, accept_error? }" },
    MethodDoc { name: "proposal.preview", cap: Some(Cap::Read), summary: "Read the staged scene as it would be after accept: one entity (`entity`) like world.get, or a list like world.query (with component values by default).", params: &[PROPOSAL, p("entity", "string", false, "GUID; missing = list entities"), p("components", "string[]", false, "list: keep entities with all of these components"), p("name", "string", false, "list: keep entities whose name contains this"), p("values", "bool", false, "list: include component values (default true)"), p("limit", "integer", false, "list: at most this many (default 1000)"), p("offset", "integer", false, "list: skip this many"), p("singletons", "bool", false, "list: add the staged singletons (default false)")], result: "{ entity, components } or { entities, total, truncated, checksum, singletons? }" },
    MethodDoc { name: "proposal.verify", cap: Some(Cap::Read), summary: "Run the scene (base) and the scene with the proposal (candidate) headlessly on the same inputs and compare checksums and metrics; optionally judge with `checks`. Captures the current scene/proposal, then runs off the host thread; one verification at a time, otherwise verify_busy. The response describes that captured state.", params: &[PROPOSAL, INPUTS, TICKS, CHECKS, SAMPLE_EVERY, SERIES], result: "verify report: { ticks, identical, first_divergence, checksums, metrics: [{ name, kind, base, candidate, delta }], recording?, checks?: { passed, results }, verified_state: { document_id, id, document_revision, proposal_revision }, lines }" },
    MethodDoc { name: "verify.self", cap: Some(Cap::Read), summary: "Baseline run of the scene against itself on the same inputs: its metrics, and for a recording whether the scene reproduces it. Same result shape as proposal.verify, without verified_state.", params: &[INPUTS, TICKS, CHECKS, SAMPLE_EVERY, SERIES], result: "verify report" },
    MethodDoc { name: "proposal.accept", cap: Some(Cap::Approve), summary: "Apply the proposal to the scene as one history entry (origin = who began it; `history.undo` takes it back). Fails with a conflict, changing nothing, if the scene changed so that an op no longer applies. Edit mode only.", params: &[PROPOSAL], result: "{ history_id, applied, checksum }" },
    MethodDoc { name: "proposal.accept_verified", cap: Some(Cap::Approve), summary: "Accept only if the scene and proposal still match verified_state from proposal.verify; otherwise return stale_verification without changing either. The state is a concurrency guard, not proof that checks passed: judge the report first. Edit mode only. Manual proposal.accept remains unguarded.", params: &[PROPOSAL, p("verified_state", "object", true, "the unchanged { document_id, id, document_revision, proposal_revision } returned by proposal.verify on this document")], result: "{ history_id, applied, checksum }" },
    MethodDoc { name: "proposal.reject", cap: Some(Cap::SceneEdit), summary: "Discard a proposal.", params: &[PROPOSAL], result: "{ ok }" },
    MethodDoc { name: "activity.list", cap: Some(Cap::Read), summary: "The activity log: what every client's requests did, one line each (newest last), with the entities touched, old/new values of field writes, and verification outcomes. A bounded ring; this call itself is not recorded.", params: &[p("since", "integer", false, "only entries with a larger `seq` (default 0 = all still kept)"), p("limit", "integer", false, "at most this many, the newest (default 200, max 2000)"), p("include_reads", "bool", false, "also the read-only requests (default false)")], result: "{ entries: [{ seq, at_ms, client, kind, method, summary, ok, read, error?, entities?, proposal?, change?, diff?, verify? }], last_seq, truncated, clients: [{ client, capabilities, requests, connected_ms }] (connected now), now_ms }" },
    MethodDoc { name: "watch.subscribe", cap: Some(Cap::Read), summary: "Have the server push notifications: `watch.tick`, `watch.history`, `watch.events`, `watch.notes`, `watch.proposals`, `watch.activity` (new activity entries), binary frame messages (`frames`, WebSocket only) and the language-neutral view stream (`viewstream`, see docs/view-stream.md; the schema arrives first as `watch.viewstream.schema`, then the frames as binary messages, or as `watch.viewstream` notifications with hex on plain TCP).", params: &[p("topics", "string[]", true, "tick | history | events | notes | proposals | activity | frames | viewstream"), p("max_fps", "integer", false, "cap for `frames` and `viewstream` (default 60)"), p("source", "string", false, "`frames` and `viewstream`: `sim` (default: the play session's frames, none in edit mode), `view` (the play frame while playing, else the scene's preview frame, sent after every edit) or `proposal:p3` (the staged scene of that proposal, edit mode only; `frames` only)"), p("include_reads", "bool", false, "`activity`: also push read-only requests (default false)"), p("view_delivery", "integer", false, "1: opt in to cursor-fenced frames/events/notes together; acceptance is explicitly echoed"), p("frame_codec", "object", false, "Opt-in version 1 with unsigned max_frame_bytes/max_baseline_bytes/max_message_bytes caps. Requires a request id, network WebSocket, source sim and exactly fenced frames/events/notes. ACK is admitted before activation; recovery uses a new watch.subscribe, never implicit retries.")], result: "{ topics, view_delivery?, subscription?, cursor?, count?, frame_codec?, sequence?, reset_generation? }" },
    MethodDoc { name: "debug.panic", cap: Some(Cap::SimControl), summary: "Test hook: make the host thread panic (refused unless the host was started with debug hooks). Used to test that a view survives a crashed host.", params: &[], result: "{ ok }" },
    MethodDoc { name: "watch.unsubscribe", cap: Some(Cap::Read), summary: "Stop pushes (all topics, or the listed ones).", params: &[p("topics", "string[]", false, "topics to stop; missing = all")], result: "{ topics }" },
];

/// The method with this name.
pub fn find(name: &str) -> Option<&'static MethodDoc> {
    METHODS.iter().find(|m| m.name == name)
}

/// The value format, in words, for `rpc.discover`.
pub const VALUE_FORMAT: &str = "Values follow the scene file and `registry.schema`: bool = true/false; integer = JSON number; \
fixed-point = JSON number with its exact decimal text (never rounded through a float; the server accepts a number or a string \
with the same text, an exponent, and rounds extra digits to 1/65536); vec2/vec3 = [x, y] / [x, y, z]; entity reference = GUID \
string `e_7f3a91c2` or null (`12v0` handle text for entities created during play); enum = variant name; flags = array of names; \
struct = object with all fields (a whole-component write may leave fields out: they take the type default); tagged value = \
object with `kind`. u64 checksums are strings `0x` + 16 hex digits.";

/// The `rpc.discover` result for a client with `caps` (`you`).
pub fn discover(client: &str, caps: Caps) -> J {
    let methods: Vec<J> = METHODS
        .iter()
        .map(|m| {
            json!({
                "name": m.name,
                "capability": m.cap.map(Cap::name),
                "summary": m.summary,
                "params": m.params.iter().map(|q| json!({"name": q.name, "type": q.ty, "required": q.required, "doc": q.doc})).collect::<Vec<_>>(),
                "result": m.result,
                "allowed": m.cap.is_none_or(|c| caps.has(c)),
            })
        })
        .collect();
    json!({
        "erp_version": 1,
        "features": {"view_delivery": [1], "frame_codec": [1]},
        "protocol": "JSON-RPC 2.0 over WebSocket (text messages) or newline-delimited JSON over TCP",
        "auth": "first message {\"method\":\"auth\",\"params\":{\"token\":...}}, or ?token= in the WebSocket URL; no token = only in dev mode",
        "capabilities": ["read", "scene_edit", "sim_control", "approve"],
        "methods": methods,
        "notifications": ["watch.tick", "watch.history", "watch.events", "watch.notes", "watch.proposals", "watch.activity", "watch.viewstream.schema", "watch.viewstream", "watch.view.inactive", "watch.frame_codec_reset"],
        "value_format": VALUE_FORMAT,
        "you": { "client": client, "capabilities": caps.list().into_iter().map(Cap::name).collect::<Vec<_>>() },
    })
}
