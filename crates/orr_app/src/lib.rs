//! Runs a [`orr_sim::Game`] in a window with almost no code of its own.
//!
//! Stages 1 to 4 of `docs/view-framework.md`: offline (one or more local players on one screen, no
//! server) or on a relay server (`--host`, `--connect`: one player per window),
//! a fixed tick from the clock, interpolation through `orr_view`, a default 2D and 3D
//! renderer, and `--screenshot` / `--ticks` for pictures that can be compared.
//! `EntityView` and `SceneView` get creates, destroys and events (also the canceled ones).
//! The simulation is never touched from here: the window reads snapshots and sends
//! input through the bridge.

// View layer: floats and the wall clock are fine here, the sim crates forbid them.
#![allow(clippy::float_arithmetic)]
#![allow(clippy::disallowed_types)]

mod app;
mod audio;
mod audio_settings;
mod camera_delay;
mod capture;
mod cli;
mod clicks;
mod clipboard;
#[cfg(any(windows, target_os = "linux"))]
#[cfg_attr(target_os = "linux", path = "console_linux.rs")]
mod console;
mod crash;
mod dial;
mod effects;
#[cfg(feature = "erp")]
mod erp;
#[cfg(all(test, feature = "erp"))]
mod erp_tests;
mod finder;
mod flash;
mod font;
mod frame_limit;
mod gamepad;
mod glyphs;
mod graphics_menu;
mod icon;
mod images;
mod input;
mod key_menu;
mod lobby;
mod look;
mod models;
mod mouse;
mod mouse_menu;
mod music;
mod net;
mod overlay;
mod picture3;
mod pace;
mod ogg_vorbis;
mod player_file;
mod presses;
mod quality;
mod rules_test;
mod save;
mod save_menu;
mod screens;
mod shake;
mod shot;
mod sound_at;
mod sound_menu;
mod start_menu;
mod tiles;
mod times;
mod trail;
mod typeset;
mod recording;
mod view2d;
mod view3d;
mod views;
mod wav;
mod window_mode;

pub use app::{App, Error};
pub use audio::{Audio, SoundHandle, SoundOut};
pub use save::{LoadedSave, SaveEntry, SaveError, SaveInfo, SaveMigration, SaveNotice, SaveStore, MAX_SAVE_BYTES, NOTICE_TIME, SAVE_VERSION};
pub use ogg_vorbis::{clip_from_ogg, OggError};
pub use wav::{clip_from_wav, WavError, MAX_WAV_BYTES};
pub use orr_audio::{AudioConfig, Bus, Clip, Listener, OfflineAudio};
pub use font::{system_font, system_font_candidates, Font, FontError, FontHandle};
pub use trail::Trail;
pub use typeset::{Align, Anchor, ScreenRect};
pub use overlay::{text_size, LabelItem, LineItem, Overlay, PictureBox, RectItem, TextItem};
pub use gamepad::{PadAxis, PadButton, PadEvent, DEADZONE, MAX_PADS, PRESS};
pub use input::{Device, InputContext, KeyLayout, Stick};
pub use key_menu::{button_label, key_label, mouse_label, KeyRow, KeyWords};
pub use dial::WheelDial;
pub use effects::{Burst, Dot, Popup};
pub use flash::Flash;
pub use shake::Shake;
pub use lobby::JoinWords;
pub use start_menu::StartWords;
pub use look::MouseLook;
pub use picture3::Picture3;
pub use quality::Quality;
pub use rules_test::RulesTest;
pub use graphics_menu::GraphicsWords;
pub use mouse_menu::{MouseWords, StickWords};
pub use save_menu::SaveWords;
pub use sound_at::SoundAt;
pub use sound_menu::{SoundRow, SoundWords, Volume};
pub use screens::{Action, ActionMap, Labels, Screen, Screens};
pub use orr_bridge::{FrameView, Lifecycle, PlayerSignal, PlayerSlot, Players, RawPlayerSignal, SignalKind};
pub use orr_render::{Camera, Camera3D, Lighting, OrbitCamera};
pub use orr_ecs::Entity;
pub use orr_view::{fp_to_f32, fp_to_transform3, fp_to_vec2, Extracted, Extracted3, Extractor, Extractor3, InterpMode, Picture, RenderItem, RenderItem3, Shape, Shape3, Style, Style3, Transform2, Transform3, Vec2};
pub use tiles::{Tile, TileLook};
pub use view2d::{picture_quad, solid_quad, View2D};
pub use orr_gfx_view::{ViewAsset, ViewAssetError, ViewAssets};
pub use view3d::{default_lighting, default_orbit, extract_default, scene_camera, Look3D, ModelDraw, View3D};
pub use views::{EntityFactory, EntityView, EventState, SceneView, ViewContext, Views};
pub use winit::event::MouseButton;
pub use winit::keyboard::KeyCode;
