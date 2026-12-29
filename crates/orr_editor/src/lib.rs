//! `orr_editor`: the egui editor of Orrery (M4 MVP).
//!
//! The success criterion is the loop *scene edit, play, rewind*: open a scene
//! (default `scenes/physics_demo.scene.yaml`), change bodies with the
//! inspector or by dragging them in the viewport, press Play, scrub the
//! timeline back, and play forward again to the same checksums.
//!
//! # The editor is a view of a simulation host
//!
//! The editor owns no document, no play session and no ERP server. The
//! simulation and the scene document live in a **host** (`orr_remote::Host`):
//! a thread of this process (the default) or another process
//! (`orr_remote_host`, `--connect`). The editor is a client: it speaks ERP
//! for everything a person does and reads the frames it draws through the
//! bridge (`orr_bridge`: `Bridge`, `SimControl`, `Snapshot`, here
//! `orr_remote::RemoteBridge`). A host thread that panics, or a remote host
//! that goes away, does not take the editor down: it says so and offers
//! Restart / Reconnect. See [`backend`] and [`editor`].
//!
//! # Pieces
//!
//! - [`editor`]: [`Editor`], the state machine (no egui): caches of host
//!   answers, actions as ERP calls, and the per-frame [`Editor::pump`].
//! - [`backend`]: [`HostSpec`], the two channels to the host.
//! - [`model`]: plain data parsed from ERP answers.
//! - [`inspector`]: widgets generated from `orr_reflect` descriptors.
//! - [`viewport`]: the render list of the frame on screen (`orr_render`),
//!   picking, and the offscreen texture shared with egui on eframe's own
//!   wgpu device.
//! - [`agent`] and [`agent_ui`]: the Agent tab, a read-only activity feed of
//!   what AI agents do through ERP (no approval step; Undo takes a change
//!   back), plus a view-only preview of the proposals an agent has open (the
//!   staged frame comes from the host as a second frame stream).
//! - [`app`]: [`EditorApp`], the `eframe::App` with all panels.
//! - [`cli`] and [`script`]: command line flags (`--scene`, `--screenshot`,
//!   `--frames`, `--play-ticks`, `--select`, `--script`) for headless checks.
//!
//! Compiled adapters support local/remote `PhysGame` and remote `Arena`.
//! Frame decoders, reflection and viewport mappings come through `orr_sample`.
//! Arena optionally claims a focused realtime keyboard slot through negotiated
//! structured ERP input. Ordinary attachment never changes agent-held input.
//!
//! This is view layer code: floats and the wall clock are fine here, but every
//! value that reaches the document goes through exact decimal parsing.
#![allow(clippy::float_arithmetic)]
#![allow(clippy::disallowed_types)]

pub mod agent;
pub mod agent_ui;
pub mod app;
mod asset_files;
pub mod backend;
pub mod cli;
#[cfg(windows)]
pub mod console;
pub mod diagnostics;
pub mod dock;
pub mod editor;
pub mod flow;
mod hosted;
pub mod inspector;
pub mod layout;
#[cfg(feature = "custom-inspector")]
pub mod custom_inspector;
pub mod game;
#[cfg(feature = "static-games")]
pub mod static_adapter;
#[cfg(feature = "static-gameplay")]
pub mod registered_project;
#[cfg(feature = "static-gameplay")]
mod registered_gameplay_view;
pub mod model;
pub mod script;
pub mod viewport;

#[cfg(feature = "package-manager")]
pub use app::{Chooser, ImportHooks};
pub use app::{EditorApp, ScreenshotJob};
pub use backend::HostSpec;
pub use editor::{Editor, Mode, Owner};
pub use model::Target;

#[cfg(feature = "sprite-package-install")]
pub(crate) mod sprite_package_install;
#[cfg(feature = "sprite-grid-authoring")]
pub(crate) mod sprite_grid_authoring;
#[cfg(feature = "sprite-rectangle-authoring")]
pub(crate) mod sprite_rectangle_authoring;
#[cfg(feature = "sprite-json-authoring")]
pub(crate) mod sprite_json_authoring;
#[cfg(feature = "sprites")]
pub mod sprite_bindings;
#[cfg(feature = "sprites")]
pub mod sprite_panel;
#[cfg(feature = "sprites")]
pub mod sprite_playback;
#[cfg(feature = "sprites")]
pub mod project;

#[cfg(feature = "scenery")]
pub mod scenery_scene;
#[cfg(feature = "scenery")]
pub mod scenery_window;
#[cfg(feature = "animated-models")]
pub mod animated_bindings;
#[cfg(feature = "animated-models")]
pub mod animated_preview;
#[cfg(feature = "animated-models")]
pub mod animated_panel;

pub mod viewport3d;
pub mod surface_library;
pub mod material_panel;
pub mod post_panel;
pub mod texture_library;
pub mod icons;
pub mod theme;
#[cfg(feature = "models")]
pub mod terrain_models;
#[cfg(feature = "models")]
pub mod view_models;
#[cfg(feature = "outdoor")]
pub mod outdoor_scene;
#[cfg(feature = "models")]
pub mod model_bindings;
#[cfg(feature = "models")]
pub mod model_panel;
#[cfg(feature = "models")]
pub mod blockout;
#[cfg(feature = "models")]
pub mod blockout_panel;
#[cfg(feature = "models")]
pub mod blockout_uv_density;

#[cfg(feature = "animated-models")]
pub mod yard_animation;

#[cfg(feature = "irradiance-probes")]
pub mod irradiance_bindings;
#[cfg(feature = "irradiance-probes")]
pub mod irradiance_bake;
#[cfg(feature = "irradiance-probes")]
pub mod irradiance_panel;

#[cfg(feature = "terrain")]
pub mod terrain_document;
#[cfg(feature = "terrain")]
pub mod terrain_panel;
#[cfg(feature = "terrain")]
pub mod terrain_pick;
#[cfg(feature = "terrain")]
pub mod terrain_ramp;

#[cfg(feature = "terrain-physics")]
pub mod terrain_physics;

#[cfg(feature = "navigation")]
pub mod navigation_panel;

#[cfg(feature = "navigation")]
pub mod navigation_view;

#[cfg(feature = "mesh-navigation")]
pub mod mesh_navigation;
#[cfg(feature = "mesh-navigation")]
pub(crate) mod mesh_context;
#[cfg(feature = "mesh-hazards")]
pub(crate) mod mesh_hazards_panel;
#[cfg(feature = "mesh-navigation")]
mod mesh_play_controls;
#[cfg(feature = "mesh-navigation")]
mod mesh_art;
#[cfg(feature = "mesh-navigation")]
mod mesh_art_import;
#[cfg(feature = "mesh-navigation")]
mod mesh_art_import_panel;
#[cfg(feature = "mesh-navigation")]
mod mesh_surface_package_panel;
#[cfg(feature = "mesh-navigation")]
mod mesh_art_panel;
#[cfg(feature = "mesh-navigation")]
mod mesh_props;
#[cfg(feature = "mesh-prop-shading")]
mod mesh_prop_shading;
#[cfg(feature = "mesh-prop-shading")]
mod mesh_prop_shading_panel;
#[cfg(feature = "mesh-navigation")]
mod mesh_prop_prefab;
#[cfg(feature = "mesh-navigation")]
mod mesh_prop_prefab_store;
#[cfg(feature = "mesh-navigation")]
mod mesh_prop_prefab_panel;
#[cfg(feature = "mesh-navigation")]
mod mesh_props_panel;
#[cfg(feature = "mesh-navigation")]
mod mesh_prop_view;
#[cfg(feature = "mesh-navigation")]
mod mesh_agent_view;
#[cfg(feature = "mesh-navigation")]
mod mesh_rotation;
#[cfg(feature = "mesh-navigation")]
mod mesh_facing;
#[cfg(feature = "mesh-navigation")]
mod mesh_camera;
#[cfg(feature = "mesh-navigation")]
mod mesh_material;
#[cfg(feature = "mesh-navigation")]
mod mesh_material_slots;
#[cfg(feature = "mesh-navigation")]
mod mesh_material_slots_panel;
#[cfg(feature = "mesh-navigation")]
mod mesh_surface;
#[cfg(feature = "mesh-navigation")]
mod mesh_camera_store;
#[cfg(feature = "mesh-navigation")]
mod mesh_camera_panel;
#[cfg(feature = "mesh-navigation")]
mod mesh_lighting;
#[cfg(feature = "mesh-navigation")]
mod mesh_lighting_store;
#[cfg(feature = "mesh-navigation")]
mod mesh_lighting_preset;
#[cfg(feature = "mesh-navigation")]
mod mesh_lighting_panel;
#[cfg(feature = "mesh-navigation")]
mod mesh_hud;
#[cfg(feature = "mesh-navigation")]
mod mesh_hud_store;
#[cfg(feature = "mesh-navigation")]
mod mesh_hud_panel;
#[cfg(feature = "mesh-mission")]
mod mesh_mission_panel;
#[cfg(feature = "mesh-mission")]
mod mesh_mission_overlay;
#[cfg(feature = "mesh-mission")]
mod mesh_game_creator;
#[cfg(feature = "mesh-hazards")]
mod mesh_hazards_creator;
#[cfg(feature = "mesh-navigation")]
mod mesh_animation_store;
#[cfg(feature = "mesh-animated-models")]
mod mesh_animation;
#[cfg(feature = "mesh-animated-models")]
mod mesh_animation_panel;
#[cfg(feature = "mesh-animated-models")]
mod mesh_animation_import;
#[cfg(feature="mesh-navigation")]
mod mesh_scene;
#[cfg(feature="mesh-navigation")]
mod mesh_workspace;
#[cfg(any(feature = "mesh-export", all(feature = "mesh-prop-delivery", target_os = "linux", target_arch = "x86_64")))]
mod player_notices;
#[cfg(feature="mesh-export")]
mod mesh_export;
#[cfg(feature="mesh-export")]
mod mesh_export_panel;
#[cfg(feature="mesh-export")]
pub mod mesh_player;
#[cfg(all(windows, target_arch = "x86_64", feature="windows-export"))]
pub mod windows_export_panel;
#[cfg(all(windows, target_arch = "x86_64", feature="windows-projects"))]
pub mod windows_project_panel;
#[cfg(feature="room-authoring")]
pub mod room_authoring_panel;
#[cfg(all(feature="room-authoring", any(test, all(any(windows, target_os="linux"), target_arch="x86_64"))))]
mod room_wall_stamp;
#[cfg(all(any(windows,target_os="linux"),target_arch="x86_64",feature="room-authoring"))]
mod room_wall_stamp_store;
#[cfg(all(any(windows,target_os="linux"),target_arch="x86_64",feature="room-authoring"))]
mod room_wall_stamp_panel;
#[cfg(feature="package-manager")]
pub mod package_manager;
#[cfg(feature = "package-manager")]
mod glb_import;
#[cfg(feature = "package-manager")]
mod license_files;
#[cfg(feature = "package-manager")]
mod model_package_import;
#[cfg(feature = "package-manager")]
mod model_package_import_panel;
#[cfg(feature="package-manager")]
pub mod package_manager_panel;
#[cfg(feature = "package-manager")]
mod package_model_preview;

/// The saved-Arena exporter of this host: the Linux ELF exporter or the Windows PE exporter.
#[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "arena-project-export"))]
pub(crate) use orr_sample::project_export as arena_exporter;
#[cfg(all(windows, target_arch = "x86_64", feature = "arena-project-export"))]
pub(crate) use orr_sample::windows_export as arena_exporter;

#[cfg(feature = "project-ui")]
pub mod project_ui;

#[cfg(any(feature="collect-ui", feature="room-ui"))]
pub mod collect_ui_panel;
#[cfg(feature="collect-ui")]
pub mod collect_ui_preview;
#[cfg(feature = "collect-ui")]
pub mod collect_ui_position;
#[cfg(feature = "collect-ui")]
pub mod collect_ui_resize;
#[cfg(feature = "collect-ui")]
pub mod collect_ui_alignment;
#[cfg(feature = "collect-ui")]
pub mod collect_ui_reparent;

#[cfg(feature = "linked-prefabs")]
pub mod linked_prefab_panel;
#[cfg(feature = "scene-prefabs")]
mod prefab_panel;

#[cfg(feature="room-project")]
pub mod room_camera_panel;

#[cfg(all(feature="room-checkpoint",target_os="linux"))]
pub mod room_checkpoint_panel;

#[cfg(feature = "mesh-hazards-export")]
pub mod mesh_hazards_player;
#[cfg(feature = "mesh-hazards-export")]
mod mesh_hazards_export;
#[cfg(feature = "mesh-hazards-export")]
mod mesh_hazards_export_panel;

#[cfg(feature = "room-project")]
pub(crate) mod room_camera_capture;

#[cfg(feature = "tilemap")]
pub mod tilemap_panel;

#[cfg(feature="room-character")]
pub mod room_character_panel;

#[cfg(feature = "terrain-surface")]
mod terrain_surface;
#[cfg(feature = "terrain-surface")]
mod terrain_surface_panel;

#[cfg(all(feature = "mesh-prop-delivery", target_os = "linux", target_arch = "x86_64"))]
pub mod mesh_prop_delivery;

#[cfg(any(feature = "sprites", feature = "terrain"))]
mod json_output;

#[cfg(any(feature="mesh-patrol",feature="terrain-patrol"))]
pub(crate) mod waypoint_order;

#[cfg(feature = "room-input-map-play")]
pub mod room_input_map_authoring;

#[cfg(feature = "sprite-clip-editor")]
pub mod sprite_clip_authoring;
#[cfg(feature = "sprite-clip-editor")]
pub mod sprite_clip_panel;
#[cfg(feature="collect-audio")]
pub mod collect_audio_panel;

/// The full scene schema a host of this build advertises as `registry.schema`:
/// with `scene-prefabs`, every prefab link profile the loader accepts
/// (`generic-v1`, plus `collect-actors-v1` for CollectDodge); otherwise scene/1.
pub(crate) fn advertised_scene_schema(types: &orr_reflect::TypeRegistry) -> String {
    #[cfg(feature = "scene-prefabs")]
    return types.prefab_json_schema();
    #[cfg(not(feature = "scene-prefabs"))]
    types.legacy_json_schema()
}
