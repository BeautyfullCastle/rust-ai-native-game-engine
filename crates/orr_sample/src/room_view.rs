//! Read-only RoomEscapeV1 presentation shared by native play and offscreen tests.
//! The scene index retains full generation-bearing entities; no numeric-index rebinding.
use crate::{
    room_project::{PreparedModels, MAX_MODEL_ASSETS, MAX_MODEL_BINDINGS},
    yard3d_view,
};
use orr_bridge::FrameView;
use orr_ecs::Entity;
use orr_games::room_escape_game::{self as game, RoomActor, RoomRun, EXIT, FLOOR, KEY, PLAYER, WALL};
#[cfg(feature = "room-animated-models")]
use orr_model::animation::{AnimatedModel, Pose, Trs};
#[cfg(feature = "room-animated-models")]
use orr_model_bindings::animation_time::sample_clip_time;
use orr_model_bindings::model_bindings::{LocalTransform, ModelKind};
use orr_physics3d::{Body, Collider};
use orr_reflect::{Guid, SceneIndex};
use orr_render::orr_rhi::{TextureFormat, Wgpu};
use orr_render::{
    Camera3D, ImportedBatch, ImportedSceneRenderer, ImportedSceneTarget, ModelRenderer,
    OffscreenTarget, OrbitCamera, PointLightSettings, RenderList3D, Renderer3D, Settings3D,
    StaticInstance,
};
#[cfg(feature = "room-animated-models")]
use orr_render::{SkinnedInstance, SkinnedModelRenderer};
use orr_view::{Extractor3, RenderItem3, Transform3};
use std::{collections::BTreeSet, sync::Arc};

pub const TARGET_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

/// The lighting of a Room that has no lights: the yard's sun and sky, without shadows.
/// The scene's own lights and environment replace it (see [`lighting_for_frame`]).
pub fn presentation_lighting() -> orr_render::Lighting {
    let mut lighting = yard3d_view::yard_lighting();
    lighting.shadows = false;
    lighting
}

/// The sun, ambient light, exposure and tone mapping of the frame's scene: the
/// `orr_gfx` lights and singletons it holds, over [`presentation_lighting`].
/// A Room draws without shadows whatever its sun says.
pub fn lighting_for_frame(frame: FrameView<'_>) -> orr_render::Lighting {
    scene_look(frame).lighting
}

/// The scene's look as a Room draws it, for a view that applies a whole
/// [`orr_gfx_view::SceneLook`] (the editor viewport): the lighting of
/// [`lighting_for_frame`] and no scene lights. A Room's point light reaches the
/// model renderer only through [`point_light_settings`], which follows the
/// light's `RoomLightRule`; drawing it as a scene light too would light the
/// models twice, light them while the rule holds it off, and leave light at its
/// first position while it follows the player. Every light keeps its editor marker.
pub fn scene_look(frame: FrameView<'_>) -> orr_gfx_view::SceneLook {
    let mut look = orr_gfx_view::scene_look(frame, &presentation_lighting());
    look.lighting.shadows = false;
    look.scene_lights = orr_render::SceneLights::default();
    look.dropped_lights = 0;
    look
}

/// The room's point light as the imported-model renderer takes it, from the
/// frame's first point `Light`. `None` while the light is off: switched off,
/// without intensity, or held back by its `RoomLightRule` in the run state.
/// A light that follows the player is at the player's position plus its offset.
pub fn point_light_settings(frame: FrameView<'_>) -> PointLightSettings {
    use orr_gfx::{Light, LIGHT_POINT};
    if !frame.registers::<Light>() {
        return PointLightSettings::default();
    }
    let Some((entity, light)) = frame.iter::<Light>().find(|(_, light)| light.kind == LIGHT_POINT) else {
        return PointLightSettings::default();
    };
    if light.enabled == 0 || light.intensity <= orr_fp::FP::ZERO {
        return PointLightSettings::default();
    }
    let mut position = orr_gfx_view::placement(frame, entity).0;
    if let Some(rule) = frame.get::<game::RoomLightRule>(entity) {
        if let Some(run) = frame.try_singleton::<RoomRun>() {
            if !rule.is_on(run) {
                return PointLightSettings::default();
            }
        }
        if rule.follow != 0 {
            let player = frame
                .iter::<RoomActor>()
                .find(|(_, actor)| actor.kind == PLAYER)
                .and_then(|(entity, _)| frame.get::<Body>(entity));
            if let Some(body) = player {
                position = [
                    (body.pos.x + rule.offset.x).to_f32(),
                    (body.pos.y + rule.offset.y).to_f32(),
                    (body.pos.z + rule.offset.z).to_f32(),
                ];
            }
        }
    }
    let channel = |v: orr_fp::FP| v.to_f32().clamp(0.0, 1.0);
    PointLightSettings {
        point_light: Some(orr_render::PointLight {
            position,
            color: [channel(light.color.x), channel(light.color.y), channel(light.color.z)],
            intensity: light.intensity.to_f32().clamp(0.0, 100.0),
            range: light.range.to_f32().clamp(0.01, 1000.0),
        }),
    }
}


/// Exact current-frame collider presentation. The collected key remains in the
/// simulation and GUID index, but is absent from both presentation paths.
pub fn items(frame: FrameView<'_>) -> Vec<RenderItem3> {
    let collected = frame.singleton::<RoomRun>().key_collected != 0;
    let mut extracted = Vec::new();
    yard3d_view::YardExtractor.extract(frame, &mut extracted);
    extracted
        .into_iter()
        .filter_map(|item| {
            let actor = frame.get::<RoomActor>(item.entity)?;
            if actor.kind == KEY && collected {
                return None;
            }
            let mut style = item.style;
            style.color = match actor.kind {
                PLAYER => [0.10, 0.65, 0.95, 1.0],
                KEY => [1.0, 0.72, 0.04, 1.0],
                EXIT => [0.12, 0.85, 0.30, 1.0],
                WALL => [0.37, 0.43, 0.55, 1.0],
                FLOOR => [0.21, 0.26, 0.30, 1.0],
                _ => return None,
            };
            Some(RenderItem3 {
                entity: item.entity,
                transform: item.transform,
                style,
            })
        })
        .collect()
}

/// Fixed oblique overview centered at the room origin, from positive X/Z.
/// Orthographic framing keeps the admitted ±16-unit room visible in either
/// landscape or portrait targets; there is no simulation camera or write-back.
pub fn camera(size: (u32, u32)) -> Camera3D {
    let view = OrbitCamera::new([0.0, 0.5, 0.0], 0.65, 1.02, 50.0).camera();
    let aspect = size.0.max(1) as f32 / size.1.max(1) as f32;
    Camera3D::orthographic(view.eye, view.target, 24.0 / aspect.min(1.0))
}

pub struct ModelPlacement {
    pub entity: Entity,
    pub model: Arc<orr_model::StaticModel>,
    pub instance: StaticInstance,
}

#[cfg(feature = "room-animated-models")]
struct AnimatedPlacement {
    entity: Entity,
    model: Arc<AnimatedModel>,
    pose: Pose,
    transform: orr_model::animation::Matrix4,
}

#[cfg(feature = "room-animated-models")]
struct FramePlacements {
    static_models: Vec<ModelPlacement>,
    animated_models: Vec<AnimatedPlacement>,
}

/// Visible placements successfully validated by the native rendering path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelPoseCounts {
    pub static_models: usize,
    pub animated_models: usize,
}

/// Validate this frame's actual model placements and sampled poses without a GPU.
/// Collected keys are validated but excluded from visible counts, as in rendering.
pub fn check_model_poses(
    frame: FrameView<'_>,
    index: &SceneIndex,
    models: &PreparedModels,
    #[cfg(feature = "room-character")] playback: Option<&crate::room_character::PlaybackCursor>,
) -> Result<ModelPoseCounts, String> {
    #[cfg(feature = "room-animated-models")]
    {
        let placed = frame_placements_with_playback(
            frame,
            index,
            models,
            #[cfg(feature = "room-character")]
            playback,
        )?;
        Ok(ModelPoseCounts {
            static_models: placed.static_models.len(),
            animated_models: placed.animated_models.len(),
        })
    }
    #[cfg(not(feature = "room-animated-models"))]
    Ok(ModelPoseCounts {
        static_models: placements(frame, index, models)?.len(),
        animated_models: 0,
    })
}

/// Body-to-world × binding-local TRS, identical to the editor model placement
/// convention. Collider extents never scale or displace the imported model.
fn instance(body: Transform3, local: LocalTransform) -> StaticInstance {
    let offset = body.rot.rotate(orr_view::Vec3::new(
        local.translation[0],
        local.translation[1],
        local.translation[2],
    ));
    let rotation = orr_view::Quat::new(
        local.rotation[0],
        local.rotation[1],
        local.rotation[2],
        local.rotation[3],
    );
    StaticInstance {
        translation: (body.pos + offset).to_array(),
        rotation: (body.rot * rotation).normalize().to_array(),
        scale: local.scale,
    }
}

/// CPU-only admission for the model kinds enabled in this Room build.
fn validate_models(models: &PreparedModels) -> Result<(), String> {
    models.document.validate()?;
    if models.document.bindings.is_empty()
        || models.document.bindings.len() > MAX_MODEL_BINDINGS
        || models.assets.is_empty()
        || models.assets.len() > MAX_MODEL_ASSETS
    {
        return Err("room presentation requires 1..=8 assets and 1..=68 bindings".into());
    }
    let mut used = BTreeSet::new();
    let mut draws = 5usize;
    for binding in models.document.bindings.values() {
        let key = (binding.package.clone(), binding.asset.clone());
        let loaded = models
            .assets
            .get(&key)
            .ok_or("room presentation missing admitted asset")?;
        binding.validate(loaded)?;
        match binding.kind {
            ModelKind::Static => {
                let model = loaded
                    .static_model()
                    .ok_or("room static binding references a non-static asset")?;
                StaticInstance {
                    translation: binding.transform.translation,
                    rotation: binding.transform.rotation,
                    scale: binding.transform.scale,
                }
                .validate_for(model)
                .map_err(|error| error.to_string())?;
                draws = draws
                    .checked_add(model.source().primitives.len())
                    .ok_or("room draw count overflow")?;
            }
            ModelKind::Animated => {
                #[cfg(feature = "room-animated-models")]
                {
                    let model = loaded
                        .animated_model()
                        .ok_or("room animated binding references a non-animated asset")?;
                    let animation = binding
                        .animation
                        .ok_or("room animated binding has no clip selection")?;
                    if model
                        .source()
                        .clips
                        .get(animation.clip_index as usize)
                        .is_none()
                    {
                        return Err("room animated binding clip is absent".into());
                    }
                    draws = draws
                        .checked_add(model.source().primitives.len())
                        .ok_or("room draw count overflow")?;
                }
                #[cfg(not(feature = "room-animated-models"))]
                return Err("Room supports static model bindings only in this build".into());
            }
        }
        if draws > orr_render::imported_scene::MAX_IMPORTED_DRAWS {
            return Err("room presentation exceeds imported draw limit".into());
        }
        used.insert(key);
    }
    if used.len() != models.assets.len() {
        return Err("room asset cache contains unbound assets".into());
    }
    crate::room_project::validate_animation_workload(models.document.bindings.values().map(
        |binding| {
            let key = (binding.package.clone(), binding.asset.clone());
            (binding, &models.assets[&key])
        },
    ))?;
    Ok(())
}

/// Reject every initial model workload/placement before a project can pass its
/// zero-tick export smoke. The player may reach any corner of the closed envelope.
pub fn admit_presentation(
    frame: FrameView<'_>,
    index: &SceneIndex,
    models: &PreparedModels,
) -> Result<(), String> {
    #[cfg(feature = "room-character")]
    if let Some(character) = &models.character {
        character.validate_bindings(frame, index, &models.document, &models.assets)?;
        if character.crossfade_ticks.unwrap_or(0) > 0 {
            let binding = &models.document.bindings[&character.player];
            let model = models.assets[&(binding.package.clone(), binding.asset.clone())]
                .animated_model()
                .ok_or("character model missing")?;
            crate::room_project::validate_decoded_model_budget_with_extra(
                models.assets.values(),
                crate::room_character::crossfade_extra_pose_bytes(model)?,
            )?;
        }
    }
    #[cfg(feature = "room-animated-models")]
    frame_placements(frame, index, models)?;
    #[cfg(not(feature = "room-animated-models"))]
    placements(frame, index, models)?;
    for (guid, binding) in &models.document.bindings {
        let entity = index
            .entity(&Guid::parse(guid)?)
            .ok_or("missing admitted model actor")?;
        let actor = frame.get::<RoomActor>(entity).ok_or("missing room actor")?;
        let body = frame.get::<Body>(entity).ok_or("missing room body")?;
        let loaded = &models.assets[&(binding.package.clone(), binding.asset.clone())];
        let mut placements = vec![orr_view::fp_to_transform3(body.pos, body.rot)];
        if actor.kind == PLAYER {
            for position_x in [-16.0, 16.0] {
                for position_z in [-16.0, 16.0] {
                    let mut transform = orr_view::fp_to_transform3(body.pos, body.rot);
                    transform.pos.x = position_x;
                    transform.pos.z = position_z;
                    placements.push(transform);
                }
            }
        }
        match binding.kind {
            ModelKind::Static => {
                let model = loaded.static_model().ok_or("missing static model")?;
                for placement in placements {
                    instance(placement, binding.transform)
                        .validate_for(model)
                        .map_err(|error| format!("room reachable model placement: {error}"))?;
                }
            }
            ModelKind::Animated => {
                #[cfg(feature = "room-animated-models")]
                {
                    let model = loaded.animated_model().ok_or("missing animated model")?;
                    let animation = binding.animation.ok_or("missing animation selection")?;
                    let clips = vec![animation.clip_index];
                    #[cfg(feature = "room-character")]
                    let clips = match &models.character {
                        Some(character) if &character.player == guid => {
                            character.mapped_clips().collect()
                        }
                        _ => clips,
                    };
                    // Stream admission poses, retaining only one at a time under
                    // the existing per-binding pose-memory budget.
                    let validate_pose = |pose: &Pose| -> Result<(), String> {
                        for transform in &placements {
                            SkinnedInstance {
                                pose,
                                transform: world_matrix(*transform, binding.transform),
                            }
                            .validate_for(model)
                            .map_err(|error| format!("room admitted animation pose: {error}"))?;
                        }
                        Ok(())
                    };
                    validate_pose(&model.rest_pose().map_err(|error| error.to_string())?)?;
                    for clip_index in clips {
                        let clip = model
                            .source()
                            .clips
                            .get(clip_index as usize)
                            .ok_or("missing selected animation clip")?;
                        for time in [0.0, clip.duration() * 0.5, clip.duration()] {
                            let pose = model
                                .sample_clip(clip_index, time)
                                .map_err(|error| error.to_string())?;
                            validate_pose(&pose)?;
                        }
                    }
                }
                #[cfg(not(feature = "room-animated-models"))]
                return Err("Room supports static model bindings only in this build".into());
            }
        }
    }
    Ok(())
}

/// The frame is closed over its GUID index: every live entity is a room actor with its
/// body and collider, or a light of the scene (at most `MAX_LIGHTS`), and each has
/// exactly one GUID. Stale generations, extra entities and duplicate reverse mappings fail.
fn validate_closure(frame: FrameView<'_>, index: &SceneIndex) -> Result<(), String> {
    let alive = frame.alive_count() as usize;
    let actors = frame.count::<RoomActor>() as usize;
    if !(3..=MAX_MODEL_BINDINGS).contains(&actors)
        || alive - actors.min(alive) > game::MAX_LIGHTS
        || index.len() != alive
        || frame.count::<Body>() as usize != actors
        || frame.count::<Collider>() as usize != actors
    {
        return Err("room presentation frame/GUID closure mismatch".into());
    }
    for (guid, entity) in index.iter() {
        let is_actor = frame.get::<RoomActor>(entity).is_some();
        if !frame.exists(entity)
            || index.guid(entity) != Some(guid)
            || (is_actor && (frame.get::<Body>(entity).is_none() || frame.get::<Collider>(entity).is_none()))
            || (!is_actor && frame.get::<orr_gfx::Light>(entity).is_none())
        {
            return Err("room presentation stale generation or GUID mapping".into());
        }
    }
    for (entity, _) in frame.iter::<RoomActor>() {
        if index.guid(entity).and_then(|guid| index.entity(guid)) != Some(entity) {
            return Err("room presentation actor has no exact GUID".into());
        }
    }
    Ok(())
}

/// Validates closure before resolving GUID bindings. Stale generations, missing
/// actors, extra actors and duplicate reverse mappings fail instead of hiding errors.
pub fn placements(
    frame: FrameView<'_>,
    index: &SceneIndex,
    models: &PreparedModels,
) -> Result<Vec<ModelPlacement>, String> {
    #[cfg(feature = "room-animated-models")]
    if models
        .document
        .bindings
        .values()
        .any(|binding| binding.kind == ModelKind::Animated)
    {
        return Err("static placement API cannot resolve animated Room bindings".into());
    }
    #[cfg(feature = "room-animated-models")]
    return Ok(frame_placements(frame, index, models)?.static_models);
    #[cfg(not(feature = "room-animated-models"))]
    {
        validate_models(models)?;
        validate_closure(frame, index)?;
        let collected = frame.singleton::<RoomRun>().key_collected != 0;
        let mut result = Vec::new();
        for (guid, binding) in &models.document.bindings {
            let guid = Guid::parse(guid)?;
            let entity = index
                .entity(&guid)
                .ok_or("room model GUID absent from current scene")?;
            let actor = frame
                .get::<RoomActor>(entity)
                .ok_or("room model actor absent")?;
            let body = frame.get::<Body>(entity).ok_or("room model body absent")?;
            let loaded = &models.assets[&(binding.package.clone(), binding.asset.clone())];
            let model = loaded.static_model().ok_or("room model is not static")?;
            let instance = instance(
                orr_view::fp_to_transform3(body.pos, body.rot),
                binding.transform,
            );
            instance
                .validate_for(model)
                .map_err(|error| error.to_string())?;
            if actor.kind == KEY && collected {
                continue;
            }
            result.push(ModelPlacement {
                entity,
                model: model.clone(),
                instance,
            });
        }
        Ok(result)
    }
}

#[cfg(feature = "room-animated-models")]
fn frame_placements(
    frame: FrameView<'_>,
    index: &SceneIndex,
    models: &PreparedModels,
) -> Result<FramePlacements, String> {
    frame_placements_with_playback(
        frame,
        index,
        models,
        #[cfg(feature = "room-character")]
        None,
    )
}

#[cfg(feature = "room-animated-models")]
fn frame_placements_with_playback(
    frame: FrameView<'_>,
    index: &SceneIndex,
    models: &PreparedModels,
    #[cfg(feature = "room-character")] playback: Option<&crate::room_character::PlaybackCursor>,
) -> Result<FramePlacements, String> {
    validate_models(models)?;
    #[cfg(feature = "room-character")]
    if let Some(character) = &models.character {
        character.validate_current_bindings(frame, index, &models.document, &models.assets)?;
    }
    validate_closure(frame, index)?;
    let collected = frame.singleton::<RoomRun>().key_collected != 0;
    let mut result = FramePlacements {
        static_models: Vec::new(),
        animated_models: Vec::new(),
    };
    for (guid, binding) in &models.document.bindings {
        let guid = Guid::parse(guid)?;
        let entity = index
            .entity(&guid)
            .ok_or("room model GUID absent from current scene")?;
        let actor = frame
            .get::<RoomActor>(entity)
            .ok_or("room model actor absent")?;
        let body = frame.get::<Body>(entity).ok_or("room model body absent")?;
        let loaded = &models.assets[&(binding.package.clone(), binding.asset.clone())];
        let body_transform = orr_view::fp_to_transform3(body.pos, body.rot);
        match binding.kind {
            ModelKind::Static => {
                let model = loaded.static_model().ok_or("room model is not static")?;
                let instance = instance(body_transform, binding.transform);
                instance
                    .validate_for(model)
                    .map_err(|error| error.to_string())?;
                if actor.kind != KEY || !collected {
                    result.static_models.push(ModelPlacement {
                        entity,
                        model: model.clone(),
                        instance,
                    });
                }
            }
            ModelKind::Animated => {
                let model = loaded
                    .animated_model()
                    .ok_or("room model is not animated")?;
                let sample_binding = || -> Result<Pose, String> {
                    let animation = binding.animation.ok_or("room model animation is absent")?;
                    let clip = model
                        .source()
                        .clips
                        .get(animation.clip_index as usize)
                        .ok_or("room model animation clip is absent")?;
                    let time = sample_clip_time(
                        frame.tick(),
                        orr_games::room_escape_game::TICK_RATE,
                        clip.duration(),
                        animation.playback,
                    )?;
                    model
                        .sample_clip(animation.clip_index, time)
                        .map_err(|error| error.to_string())
                };
                #[cfg(feature = "room-character")]
                let pose = match &models.character {
                    Some(character) if character.player == guid.to_string() => match playback {
                        Some(cursor) => cursor
                            .pose(
                                character,
                                model,
                                frame,
                                crate::room_character::PlaybackContext {
                                    entity,
                                    tick_rate: orr_games::room_escape_game::TICK_RATE,
                                    rest: false,
                                    revision: 0,
                                },
                            )?
                            .clone(),
                        None => crate::room_character::sample_pose(
                            character,
                            model,
                            frame,
                            orr_games::room_escape_game::TICK_RATE,
                            false,
                        )?,
                    },
                    _ => sample_binding()?,
                };
                #[cfg(not(feature = "room-character"))]
                let pose = sample_binding()?;
                #[cfg(feature = "room-character")]
                let transform = if let Some(character) = models.character.as_ref().filter(|character| character.player == guid.to_string() && character.motion.and_then(|motion| motion.facing).is_some()) {
                    let yaw = match playback {
                        Some(cursor) => cursor.facing_yaw(character, model, frame, crate::room_character::PlaybackContext {
                            entity, tick_rate: orr_games::room_escape_game::TICK_RATE, rest: false, revision: 0,
                        })?,
                        None => 0.0,
                    };
                    facing_world_matrix(body_transform, binding.transform, yaw)?
                } else { world_matrix(body_transform, binding.transform) };
                #[cfg(not(feature = "room-character"))]
                let transform = world_matrix(body_transform, binding.transform);
                SkinnedInstance {
                    pose: &pose,
                    transform,
                }
                .validate_for(model)
                .map_err(|error| error.to_string())?;
                if actor.kind != KEY || !collected {
                    result.animated_models.push(AnimatedPlacement {
                        entity,
                        model: model.clone(),
                        pose,
                        transform,
                    });
                }
            }
        }
    }
    Ok(result)
}

/// Compose presentation facing between the admitted body and authored local TRS.
/// Local offsets rotate about the body origin; no binding or Frame is modified.
#[cfg(feature = "room-character")]
pub fn facing_world_matrix(body: Transform3, local: LocalTransform, yaw: f32) -> Result<orr_model::animation::Matrix4, String> {
    if !yaw.is_finite() { return Err("Room character facing yaw must be finite".into()); }
    if yaw == 0.0 { return Ok(world_matrix(body, local)); }
    let body = Trs { translation:body.pos.to_array(),rotation:body.rot.to_array(),scale:[1.0;3] }.matrix();
    let facing = Trs { rotation:orr_view::Quat::from_axis_angle(orr_view::Vec3::new(0.0,1.0,0.0),yaw).to_array(),..Trs::default() }.matrix();
    let local = Trs {translation:local.translation,rotation:local.rotation,scale:local.scale}.matrix();
    Ok(matrix_multiply(matrix_multiply(body,facing),local))
}

#[cfg(feature = "room-animated-models")]
fn world_matrix(body: Transform3, local: LocalTransform) -> orr_model::animation::Matrix4 {
    let body = Trs {
        translation: body.pos.to_array(),
        rotation: body.rot.to_array(),
        scale: [1.0; 3],
    }
    .matrix();
    let local = Trs {
        translation: local.translation,
        rotation: local.rotation,
        scale: local.scale,
    }
    .matrix();
    matrix_multiply(body, local)
}

#[cfg(feature = "room-animated-models")]
fn matrix_multiply(
    left: orr_model::animation::Matrix4,
    right: orr_model::animation::Matrix4,
) -> orr_model::animation::Matrix4 {
    std::array::from_fn(|column| {
        std::array::from_fn(|row| {
            left[0][row] * right[column][0]
                + left[1][row] * right[column][1]
                + left[2][row] * right[column][2]
                + left[3][row] * right[column][3]
        })
    })
}

struct CachedModel {
    model: Arc<orr_model::StaticModel>,
    renderer: ModelRenderer<Wgpu>,
    instances: Vec<StaticInstance>,
}

#[cfg(feature = "room-animated-models")]
struct CachedAnimatedModel {
    model: Arc<AnimatedModel>,
    renderer: SkinnedModelRenderer<Wgpu>,
}

/// One immutable admitted asset cache and one shared-depth, single-clear pass.
/// Construction performs no filesystem reads and must follow project admission.
pub struct RoomRenderer {
    target: OffscreenTarget<Wgpu>,
    core: RoomRenderCore,
}

struct RoomRenderCore {
    format: TextureFormat,
    procedural: Renderer3D<Wgpu>,
    imported: ImportedSceneRenderer<Wgpu>,
    models: Vec<CachedModel>,
    #[cfg(feature = "room-animated-models")]
    animated_models: Vec<CachedAnimatedModel>,
}
impl RoomRenderer {
    pub fn new(rhi: &Wgpu, size: (u32, u32), models: &PreparedModels) -> Result<Self, String> {
        Self::new_with_format(rhi, size, models, TARGET_FORMAT)
    }

    /// Construct pipelines for an admitted window surface format. The same
    /// format is used by the optional owned offscreen target and direct draws.
    pub fn new_with_format(
        rhi: &Wgpu,
        size: (u32, u32),
        models: &PreparedModels,
        format: TextureFormat,
    ) -> Result<Self, String> {
        validate_models(models)?;
        if size.0 == 0 || size.1 == 0 || size.0 > 4096 || size.1 > 4096 {
            return Err("room target must be 1..=4096 pixels per dimension".into());
        }
        // The coordinator is CPU-only until draw. Check the complete admitted
        // local-placement workload before creating any GPU model or target.
        let imported =
            ImportedSceneRenderer::new(rhi.clone(), format).map_err(|e| e.to_string())?;
        let mut admission = Vec::new();
        #[cfg(feature = "room-animated-models")]
        let mut animated_admission = Vec::new();
        for (key, loaded) in &models.assets {
            let instances: Vec<_> = models
                .document
                .bindings
                .values()
                .filter(|binding| (&binding.package, &binding.asset) == (&key.0, &key.1))
                .map(|binding| StaticInstance {
                    translation: binding.transform.translation,
                    rotation: binding.transform.rotation,
                    scale: binding.transform.scale,
                })
                .collect();
            if let Some(model) = loaded.static_model() {
                admission.push((model, instances));
            } else {
                #[cfg(feature = "room-animated-models")]
                {
                    let model = loaded
                        .animated_model()
                        .ok_or("room cache contains an unsupported model kind")?;
                    let animated_instances = models
                        .document
                        .bindings
                        .values()
                        .filter(|binding| (&binding.package, &binding.asset) == (&key.0, &key.1))
                        .map(|binding| {
                            let animation = binding
                                .animation
                                .ok_or("room animated binding has no clip selection")?;
                            let pose = model
                                .sample_clip(animation.clip_index, 0.0)
                                .map_err(|error| error.to_string())?;
                            let transform = world_matrix(
                                Transform3 {
                                    pos: orr_view::Vec3::new(0.0, 0.0, 0.0),
                                    rot: orr_view::Quat::new(0.0, 0.0, 0.0, 1.0),
                                },
                                binding.transform,
                            );
                            Ok((pose, transform))
                        })
                        .collect::<Result<Vec<_>, String>>()?;
                    animated_admission.push((model, animated_instances));
                }
                #[cfg(not(feature = "room-animated-models"))]
                return Err("room cache requires static models".into());
            }
        }
        let prepared: Vec<_> = admission
            .iter()
            .map(|(model, instances)| (model.as_ref(), instances.as_slice()))
            .collect();
        let mut empty = RenderList3D::new();
        empty.lighting = presentation_lighting();
        #[cfg(feature = "room-animated-models")]
        {
            let animated_prepared: Vec<_> = animated_admission
                .iter()
                .map(|(model, poses)| {
                    let instances: Vec<_> = poses
                        .iter()
                        .map(|(pose, transform)| SkinnedInstance {
                            pose,
                            transform: *transform,
                        })
                        .collect();
                    (model.as_ref(), instances)
                })
                .collect();
            let animated_refs: Vec<_> = animated_prepared
                .iter()
                .map(|(model, instances)| (*model, instances.as_slice()))
                .collect();
            imported
                .preflight_mixed(
                    size,
                    &camera(size),
                    &empty.lighting,
                    &PointLightSettings::default(),
                    &empty,
                    &prepared,
                    &animated_refs,
                )
                .map_err(|error| error.to_string())?;
        }
        #[cfg(not(feature = "room-animated-models"))]
        imported
            .preflight(
                size,
                &camera(size),
                &empty.lighting,
                &PointLightSettings::default(),
                &empty,
                &prepared,
            )
            .map_err(|e| e.to_string())?;
        let mut cache = Vec::new();
        #[cfg(feature = "room-animated-models")]
        let mut animated_cache = Vec::new();
        for loaded in models.assets.values() {
            if let Some(model) = loaded.static_model() {
                cache.push(CachedModel {
                    model: model.clone(),
                    renderer: ModelRenderer::new(rhi.clone(), format, (**model).clone())
                        .map_err(|error| error.to_string())?,
                    instances: Vec::new(),
                });
            } else {
                #[cfg(feature = "room-animated-models")]
                {
                    let model = loaded
                        .animated_model()
                        .ok_or("room cache contains unsupported model kind")?;
                    animated_cache.push(CachedAnimatedModel {
                        model: model.clone(),
                        renderer: SkinnedModelRenderer::new(rhi.clone(), format, (**model).clone())
                            .map_err(|error| error.to_string())?,
                    });
                }
                #[cfg(not(feature = "room-animated-models"))]
                return Err("room cache requires static models".into());
            }
        }
        Ok(Self {
            target: OffscreenTarget::new(rhi, size.0, size.1, format),
            core: RoomRenderCore {
                format,
                procedural: Renderer3D::with_settings(rhi.clone(), format, Settings3D::LOW),
                imported,
                models: cache,
                #[cfg(feature = "room-animated-models")]
                animated_models: animated_cache,
            },
        })
    }
    pub fn target(&self) -> &OffscreenTarget<Wgpu> {
        &self.target
    }
    pub fn read_rgba8(&self) -> Vec<u8> {
        self.target.read_rgba8()
    }

    /// Resize only the owned offscreen target. Direct surface drawing uses the
    /// dimensions of the acquired surface texture supplied to render_to.
    pub fn resize(&mut self, size: (u32, u32)) -> Result<(), String> {
        if size.0 == 0 || size.1 == 0 || size.0 > 4096 || size.1 > 4096 {
            return Err("room target must be 1..=4096 pixels per dimension".into());
        }
        self.target.resize(size.0, size.1);
        Ok(())
    }

    pub fn render(
        &mut self,
        frame: FrameView<'_>,
        index: &SceneIndex,
        models: &PreparedModels,
        camera: &Camera3D,
    ) -> Result<(), String> {
        let target = ImportedSceneTarget {
            view: self.target.render_view(),
            size: self.target.size(),
            format: self.core.format,
            sample_count: 1,
        };
        self.core.render(
            frame,
            index,
            models,
            camera,
            target,
            #[cfg(feature = "room-character")]
            None,
        )
    }

    /// Draw directly into a window-owned texture without readback, copying, or
    /// another shader. The caller supplies a single-sample view on this device.
    pub fn render_to(
        &mut self,
        frame: FrameView<'_>,
        index: &SceneIndex,
        models: &PreparedModels,
        camera: &Camera3D,
        target: ImportedSceneTarget<'_, Wgpu>,
    ) -> Result<(), String> {
        self.core.render(
            frame,
            index,
            models,
            camera,
            target,
            #[cfg(feature = "room-character")]
            None,
        )
    }
    #[cfg(feature = "room-character")]
    pub fn render_with_playback(
        &mut self,
        frame: FrameView<'_>,
        index: &SceneIndex,
        models: &PreparedModels,
        camera: &Camera3D,
        playback: &crate::room_character::PlaybackCursor,
    ) -> Result<(), String> {
        let target = ImportedSceneTarget {
            view: self.target.render_view(),
            size: self.target.size(),
            format: self.core.format,
            sample_count: 1,
        };
        self.core
            .render(frame, index, models, camera, target, Some(playback))
    }
    #[cfg(feature = "room-character")]
    #[allow(clippy::too_many_arguments)]
    pub fn render_to_with_playback(
        &mut self,
        frame: FrameView<'_>,
        index: &SceneIndex,
        models: &PreparedModels,
        camera: &Camera3D,
        target: ImportedSceneTarget<'_, Wgpu>,
        playback: &crate::room_character::PlaybackCursor,
    ) -> Result<(), String> {
        self.core
            .render(frame, index, models, camera, target, Some(playback))
    }
}

impl RoomRenderCore {
    #[allow(clippy::too_many_arguments)]
    fn render(
        &mut self,
        frame: FrameView<'_>,
        index: &SceneIndex,
        models: &PreparedModels,
        camera: &Camera3D,
        target: ImportedSceneTarget<'_, Wgpu>,
        #[cfg(feature = "room-character")] playback: Option<&crate::room_character::PlaybackCursor>,
    ) -> Result<(), String> {
        // Check caller metadata before changing retained instance lists or GPU state.
        if target.sample_count != 1 {
            return Err("room target requires one sample".into());
        }
        if target.format != self.format {
            return Err("room target format differs from admitted renderer format".into());
        }
        if target.size.0 == 0 || target.size.1 == 0 || target.size.0 > 4096 || target.size.1 > 4096
        {
            return Err("room target must be 1..=4096 pixels per dimension".into());
        }
        #[cfg(feature = "room-animated-models")]
        let frame_placements = frame_placements_with_playback(
            frame,
            index,
            models,
            #[cfg(feature = "room-character")]
            playback,
        )?;
        #[cfg(not(feature = "room-animated-models"))]
        let placed = placements(frame, index, models)?;
        // Reject replaced/reopened content, including hidden-key assets. Never upload
        // a new model while rendering or trust package/asset strings as GPU identity.
        #[cfg(feature = "room-animated-models")]
        let identities_match = {
            models.assets.len() == self.models.len() + self.animated_models.len()
                && models.assets.values().all(|loaded| match loaded.kind() {
                    ModelKind::Static => loaded.static_model().is_some_and(|model| {
                        self.models
                            .iter()
                            .any(|cached| Arc::ptr_eq(&cached.model, model))
                    }),
                    ModelKind::Animated => loaded.animated_model().is_some_and(|model| {
                        self.animated_models
                            .iter()
                            .any(|cached| Arc::ptr_eq(&cached.model, model))
                    }),
                })
        };
        #[cfg(not(feature = "room-animated-models"))]
        let identities_match = models.assets.len() == self.models.len()
            && models.assets.values().all(|loaded| {
                loaded.static_model().is_some_and(|model| {
                    self.models
                        .iter()
                        .any(|cached| Arc::ptr_eq(&cached.model, model))
                })
            });
        if !identities_match {
            return Err("room renderer asset identity changed; reopen renderer".into());
        }
        let mut groups = vec![Vec::new(); self.models.len()];
        #[cfg(feature = "room-animated-models")]
        let mut animated_groups = vec![Vec::new(); self.animated_models.len()];
        #[cfg(feature = "room-animated-models")]
        for placement in &frame_placements.animated_models {
            let slot = self
                .animated_models
                .iter()
                .position(|cached| Arc::ptr_eq(&cached.model, &placement.model))
                .ok_or("room animated placement not in admitted GPU cache")?;
            animated_groups[slot].push(SkinnedInstance {
                pose: &placement.pose,
                transform: placement.transform,
            });
        }
        #[cfg(feature = "room-animated-models")]
        for placement in &frame_placements.static_models {
            let slot = self
                .models
                .iter()
                .position(|cached| Arc::ptr_eq(&cached.model, &placement.model))
                .ok_or("room placement not in admitted GPU cache")?;
            groups[slot].push(placement.instance);
        }
        #[cfg(not(feature = "room-animated-models"))]
        for placement in &placed {
            let slot = self
                .models
                .iter()
                .position(|cached| Arc::ptr_eq(&cached.model, &placement.model))
                .ok_or("room placement not in admitted GPU cache")?;
            groups[slot].push(placement.instance);
        }
        #[cfg(feature = "room-animated-models")]
        let bound: BTreeSet<_> = frame_placements
            .static_models
            .iter()
            .map(|placement| placement.entity)
            .chain(
                frame_placements
                    .animated_models
                    .iter()
                    .map(|placement| placement.entity),
            )
            .collect();
        #[cfg(not(feature = "room-animated-models"))]
        let bound: BTreeSet<_> = placed.iter().map(|p| p.entity).collect();
        let visible: Vec<_> = items(frame)
            .into_iter()
            .filter(|item| !bound.contains(&item.entity))
            .collect();
        let mut list = RenderList3D::new();
        // The scene's own lights and environment light the room, read from this frame.
        list.lighting = lighting_for_frame(frame);
        let point_light = point_light_settings(frame);
        yard3d_view::fill_list(&visible, &mut list);
        let prepared: Vec<_> = self
            .models
            .iter()
            .zip(&groups)
            .filter(|(_, instances)| !instances.is_empty())
            .map(|(entry, instances)| (entry.model.as_ref(), instances.as_slice()))
            .collect();
        #[cfg(feature = "room-animated-models")]
        {
            let animated_prepared: Vec<_> = self
                .animated_models
                .iter()
                .zip(&animated_groups)
                .filter(|(_, instances)| !instances.is_empty())
                .map(|(entry, instances)| (entry.model.as_ref(), instances.as_slice()))
                .collect();
            self.imported
                .preflight_mixed(
                    target.size,
                    camera,
                    &list.lighting,
                    &point_light,
                    &list,
                    &prepared,
                    &animated_prepared,
                )
                .map_err(|error| error.to_string())?;
        }
        #[cfg(not(feature = "room-animated-models"))]
        self.imported
            .preflight(
                target.size,
                camera,
                &list.lighting,
                &point_light,
                &list,
                &prepared,
            )
            .map_err(|e| e.to_string())?;
        for (entry, group) in self.models.iter_mut().zip(groups) {
            entry.instances = group;
        }
        let mut batches = vec![ImportedBatch::Procedural {
            renderer: &mut self.procedural,
            list: &list,
        }];
        for entry in &mut self.models {
            if !entry.instances.is_empty() {
                batches.push(ImportedBatch::StaticInstances {
                    renderer: &mut entry.renderer,
                    instances: &entry.instances,
                });
            }
        }
        #[cfg(feature = "room-animated-models")]
        for (entry, instances) in self.animated_models.iter_mut().zip(&animated_groups) {
            if !instances.is_empty() {
                batches.push(ImportedBatch::Skinned {
                    renderer: &mut entry.renderer,
                    instances,
                });
            }
        }
        self.imported
            .draw(
                target,
                camera,
                &list.lighting,
                &point_light,
                &mut batches,
            )
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orr_fp::{fp, FPVec3};
    use orr_games::room_escape_game::{RoomConfig, RoomEscapeV1};
    use orr_sim::{Game, Simulation};

    #[test]
    fn current_pose_and_collected_key_are_read_only() {
        let mut frame = orr_ecs::Frame::new(Simulation::<RoomEscapeV1>::build_registry());
        RoomEscapeV1::setup(&mut frame, &RoomConfig);
        let player = FrameView::of(&frame)
            .iter::<RoomActor>()
            .find(|(_, actor)| actor.kind == PLAYER)
            .unwrap()
            .0;
        let key = FrameView::of(&frame)
            .iter::<RoomActor>()
            .find(|(_, actor)| actor.kind == KEY)
            .unwrap()
            .0;
        frame.get_mut::<Body>(player).unwrap().pos = FPVec3::new(fp!(2), fp!(0.5), fp!(-3));
        let before = frame.to_bytes();
        let rendered = items(FrameView::of(&frame));
        assert_eq!(
            rendered
                .iter()
                .find(|item| item.entity == player)
                .unwrap()
                .transform
                .pos
                .to_array(),
            [2.0, 0.5, -3.0]
        );
        assert!(rendered.iter().any(|item| item.entity == key));
        assert_eq!(frame.to_bytes(), before);
        frame.singleton_mut::<RoomRun>().key_collected = 1;
        let before = frame.to_bytes();
        assert!(!items(FrameView::of(&frame))
            .iter()
            .any(|item| item.entity == key));
        assert!(frame.exists(key));
        assert_eq!(frame.to_bytes(), before);
    }

    #[test]
    fn local_translation_rotates_with_body_and_scale_stays_local() {
        let body = Transform3 {
            pos: orr_view::Vec3::new(3.0, 4.0, 5.0),
            rot: orr_view::Quat::new(0.0, 1.0, 0.0, 0.0),
        };
        let result = instance(
            body,
            LocalTransform {
                translation: [1.0, 2.0, 3.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [2.0, 3.0, 4.0],
            },
        );
        assert_eq!(result.translation, [2.0, 6.0, 2.0]);
        assert_eq!(result.rotation, [0.0, 1.0, 0.0, 0.0]);
        assert_eq!(result.scale, [2.0, 3.0, 4.0]);
    }

    #[cfg(feature = "room-animated-models")]
    #[test]
    fn animated_world_matrix_composes_body_before_binding_local_transform() {
        let result = world_matrix(
            Transform3 {
                pos: orr_view::Vec3::new(3.0, 4.0, 5.0),
                rot: orr_view::Quat::new(0.0, 1.0, 0.0, 0.0),
            },
            LocalTransform {
                translation: [1.0, 2.0, 3.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [2.0, 3.0, 4.0],
            },
        );
        assert_eq!([result[3][0], result[3][1], result[3][2]], [2.0, 6.0, 2.0]);
        assert_eq!(
            [result[0][0], result[1][1], result[2][2]],
            [-2.0, 3.0, -4.0]
        );
    }

    #[cfg(feature = "room-animated-models")]
    #[test]
    fn animated_sampling_uses_fixed_room_ticks_and_once_loop_policies() {
        use orr_model_bindings::model_bindings::PlaybackMode;

        assert_eq!(
            sample_clip_time(0, 60, 2.0, PlaybackMode::Loop).unwrap(),
            0.0
        );
        assert_eq!(
            sample_clip_time(60, 60, 2.0, PlaybackMode::Loop).unwrap(),
            1.0
        );
        assert_eq!(
            sample_clip_time(120, 60, 2.0, PlaybackMode::Loop).unwrap(),
            0.0
        );
        assert_eq!(
            sample_clip_time(60, 60, 2.0, PlaybackMode::Once).unwrap(),
            1.0
        );
        assert_eq!(
            sample_clip_time(120, 60, 2.0, PlaybackMode::Once).unwrap(),
            2.0
        );
        assert_eq!(
            sample_clip_time(u64::MAX, 60, 0.0, PlaybackMode::Loop).unwrap(),
            0.0
        );
        let once_end = sample_clip_time(u64::MAX, 60, 3.25, PlaybackMode::Once).unwrap();
        assert_eq!(once_end, 3.25);
        let loop_time = sample_clip_time(u64::MAX, 60, 2.0, PlaybackMode::Loop).unwrap();
        assert!((0.0..2.0).contains(&loop_time));
        assert!(sample_clip_time(1, 0, 1.0, PlaybackMode::Once).is_err());
    }
}

#[cfg(feature = "room-character")]
#[derive(Clone, Copy)]
pub struct PresentationTime {
    pub tick_rate: u32,
    pub rest: bool,
}
#[cfg(feature = "room-character")]
impl Default for PresentationTime {
    fn default() -> Self {
        Self {
            tick_rate: orr_games::room_escape_game::TICK_RATE,
            rest: false,
        }
    }
}
#[cfg(feature = "room-character")]
pub fn observe_character(
    cursor: &mut crate::room_character::PlaybackCursor,
    frame: FrameView<'_>,
    index: &SceneIndex,
    models: &PreparedModels,
    time: PresentationTime,
) -> Result<(), String> {
    let Some(character) = &models.character else {
        cursor.reset();
        return Ok(());
    };
    character.validate_current_bindings(frame, index, &models.document, &models.assets)?;
    let entity = index
        .entity(&Guid::parse(&character.player)?)
        .ok_or("character entity missing")?;
    let binding = &models.document.bindings[&character.player];
    let model = models.assets[&(binding.package.clone(), binding.asset.clone())]
        .animated_model()
        .ok_or("character model missing")?;
    cursor.observe(
        character,
        model,
        frame,
        crate::room_character::PlaybackContext {
            entity,
            tick_rate: time.tick_rate,
            rest: time.rest,
            revision: 0,
        },
    )?;
    Ok(())
}

/// The exact observed pose and instance matrix consumed by native rendering.
#[cfg(feature = "room-character")]
pub fn observed_character_placement(
    frame: FrameView<'_>, index: &SceneIndex, models: &PreparedModels,
    playback: &crate::room_character::PlaybackCursor,
) -> Result<Option<CharacterPlacement>, String> {
    let Some(character) = &models.character else { return Ok(None); };
    let entity = index.entity(&Guid::parse(&character.player)?).ok_or("character entity missing")?;
    let placements = frame_placements_with_playback(frame,index,models,Some(playback))?;
    let placed = placements.animated_models.into_iter().find(|placed|placed.entity==entity).ok_or("observed character placement missing")?;
    Ok(Some(CharacterPlacement {entity,model:placed.model,pose:placed.pose,transform:placed.transform}))
}

/// Stateless character sampling for diagnostics; runtime draws use the observed cursor.
#[cfg(feature = "room-character")]
pub struct CharacterPlacement {
    pub entity: Entity,
    pub model: Arc<AnimatedModel>,
    pub pose: Pose,
    pub transform: orr_model::animation::Matrix4,
}
#[cfg(feature = "room-character")]
pub fn character_placement(
    frame: FrameView<'_>,
    index: &SceneIndex,
    models: &PreparedModels,
    time: PresentationTime,
) -> Result<Option<CharacterPlacement>, String> {
    let Some(character) = &models.character else {
        return Ok(None);
    };
    let placements = frame_placements(frame, index, models)?;
    let entity = index
        .entity(&Guid::parse(&character.player)?)
        .ok_or("character entity missing")?;
    let placed = placements
        .animated_models
        .into_iter()
        .find(|placed| placed.entity == entity)
        .ok_or("character placement missing")?;
    let pose = crate::room_character::sample_pose(
        character,
        &placed.model,
        frame,
        time.tick_rate,
        time.rest,
    )?;
    Ok(Some(CharacterPlacement {
        entity,
        model: placed.model,
        pose,
        transform: placed.transform,
    }))
}

#[cfg(test)]
mod scene_lighting_tests {
    use super::*;
    use orr_fp::{fp, FPVec3, FP};
    use orr_games::room_escape_game::{RoomConfig, RoomLightRule, ACTIVATION_KEY_MISSING, TICK_RATE};
    use orr_gfx::{Environment, Light, LIGHT_DIRECTIONAL, LIGHT_POINT};

    fn room() -> orr_ecs::Frame {
        orr_sim::Simulation::<game::RoomEscapeV1>::new(RoomConfig, TICK_RATE, 42).frame().clone()
    }
    fn add_light(frame: &mut orr_ecs::Frame, light: Light, position: FPVec3, rotation: FPVec3) -> Entity {
        let entity = frame.spawn();
        frame.add(entity, orr_gfx::Transform3 { position, rotation, ..Default::default() });
        frame.add(entity, light);
        entity
    }
    fn assert_close(a: [f32; 3], b: [f32; 3]) {
        assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3), "{a:?} vs {b:?}");
    }

    #[test]
    fn a_room_without_lights_keeps_the_legacy_lighting_and_has_no_point_light() {
        let frame = room();
        let mut legacy = yard3d_view::yard_lighting();
        legacy.shadows = false;
        assert_eq!(lighting_for_frame(FrameView::of(&frame)), legacy);
        assert_eq!(point_light_settings(FrameView::of(&frame)), PointLightSettings::default());
    }

    #[test]
    fn the_sun_and_the_environment_reach_the_lighting_without_shadows() {
        let mut frame = room();
        // Faces along (-0.3, -0.8, -0.5) normalized: pitch 'down' is positive.
        let d: [f64; 3] = [-0.3, -0.8, -0.5];
        let n = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let pitch = (-d[1] / n).asin().to_degrees();
        let yaw = d[0].atan2(d[2]).to_degrees();
        add_light(
            &mut frame,
            Light {
                kind: LIGHT_DIRECTIONAL,
                color: FPVec3::new(fp!(1), fp!(0.85), fp!(0.6)),
                intensity: fp!(2.4),
                cast_shadows: 1,
                ..Light::default()
            },
            FPVec3::ZERO,
            FPVec3::new(FP::from_f64(pitch), FP::from_f64(yaw), FP::ZERO),
        );
        frame.set_singleton(Environment {
            sky_color: FPVec3::new(fp!(0.4), fp!(0.55), fp!(0.9)),
            ground_color: FPVec3::new(fp!(0.2), fp!(0.18), fp!(0.16)),
            ambient: fp!(0.4),
        });
        let lighting = lighting_for_frame(FrameView::of(&frame));
        let direction = lighting.direction;
        assert_close(direction, [(d[0] / n) as f32, (d[1] / n) as f32, (d[2] / n) as f32]);
        assert_close(lighting.color, [1.0, 0.85, 0.6]);
        assert!((lighting.intensity - 2.4).abs() < 1e-3);
        assert_close(lighting.sky, [0.4, 0.55, 0.9]);
        assert_close(lighting.ground, [0.2, 0.18, 0.16]);
        assert!((lighting.ambient - 0.4).abs() < 1e-3);
        assert!(!lighting.shadows, "a room draws without shadows, even when its sun casts them");
        assert_eq!(point_light_settings(FrameView::of(&frame)), PointLightSettings::default());
    }

    #[test]
    fn a_point_light_follows_the_player_and_goes_out_by_its_rule() {
        let mut frame = room();
        let light = Light {
            kind: LIGHT_POINT,
            color: FPVec3::new(fp!(1), fp!(0.9), fp!(0.7)),
            intensity: fp!(3),
            range: fp!(12),
            ..Light::default()
        };
        let entity = add_light(&mut frame, light, FPVec3::new(FP::ZERO, fp!(4), FP::ZERO), FPVec3::ZERO);
        let fixed = point_light_settings(FrameView::of(&frame)).point_light.unwrap();
        assert_eq!(fixed.position, [0.0, 4.0, 0.0]);
        assert_close(fixed.color, [1.0, 0.9, 0.7]);
        assert_eq!((fixed.intensity, fixed.range), (3.0, 12.0));
        // Following the player at (0, 0.5, 0) with the offset (0, 2, 0).
        frame.add(
            entity,
            RoomLightRule { follow: 1, activation: ACTIVATION_KEY_MISSING, offset: FPVec3::new(FP::ZERO, fp!(2), FP::ZERO) },
        );
        let carried = point_light_settings(FrameView::of(&frame)).point_light.unwrap();
        assert_eq!(carried.position, [0.0, 2.5, 0.0]);
        // Once the key is collected, KeyMissing puts the light out.
        let mut run = *frame.singleton::<RoomRun>();
        run.key_collected = 1;
        frame.set_singleton(run);
        assert_eq!(point_light_settings(FrameView::of(&frame)), PointLightSettings::default());
        // A light that is switched off gives nothing.
        let mut off = frame.clone();
        let mut run = *off.singleton::<RoomRun>();
        run.key_collected = 0;
        off.set_singleton(run);
        off.get_mut::<Light>(entity).unwrap().enabled = 0;
        assert_eq!(point_light_settings(FrameView::of(&off)), PointLightSettings::default());
    }
}

#[cfg(all(test, feature="room-character"))]
#[path="room_view/facing_tests.rs"]
mod facing_tests;
