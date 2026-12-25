//! Coordinator-only single-sample hooks. Standalone Renderer3D keeps its original
//! MSAA/shadow/LOD path. Composed frames use the original full-detail meshes.
use super::*;
use crate::point_light::PointLightSettings;

/// Combined procedural meshes and debug lines admitted across a composed frame.
pub const MAX_PROCEDURAL_INSTANCES: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProceduralSceneError {
    Multisampling,
    InstanceLimit,
    InvalidInstance,
}
impl std::fmt::Display for ProceduralSceneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Multisampling => "composed procedural renderer requires one sample",
            Self::InstanceLimit => "composed procedural instance/line limit exceeded",
            Self::InvalidInstance => "procedural instances require bounded finite data, unit rotations, positive scale, and nonnegative materials/line widths",
        })
    }
}
impl std::error::Error for ProceduralSceneError {}

pub(crate) struct PreparedProcedural {
    globals: Globals,
    ranges: [std::ops::Range<u32>; 4],
    /// Instances of each kind the main pass draws: the first ones of its range.
    visible: [u32; 4],
    /// Each kind's instances with the visible ones first, when culling reordered them.
    ordered: Option<[Vec<Instance3D>; 4]>,
    /// For each of the list's surface shader shapes, whether the main pass draws it; `None` draws all.
    surface_shown: Option<Vec<bool>>,
    /// The same for the list's hulls.
    hull_shown: Option<Vec<bool>>,
    lines: u32,
    stats: FrameStats,
}

impl PreparedProcedural {
    /// Gives the batch the scene lights of the frame, which every batch of the frame shares.
    pub(crate) fn set_scene_lights(&mut self, lights: &crate::SceneLights) {
        self.globals.scene_lights = lights.uniform();
    }
}
impl PreparedProcedural {
    /// Replace only the main matrix; directional-light/shadow data is unchanged.
    pub(crate) fn set_view_proj(&mut self, matrix: [[f32; 4]; 4]) {
        self.globals.view_proj = matrix;
    }

    #[cfg(feature = "irradiance-probes")]
    pub(crate) fn set_irradiance(&mut self, uniform: crate::IrradianceUniform) {
        self.globals.irradiance = uniform;
    }
}

pub(crate) fn procedural_draw_count(list: &RenderList3D) -> Result<usize, ProceduralSceneError> {
    let mut total = list.lines.len() + list.surfaces.len() + list.hulls.len();
    for kind in MeshKind::ALL {
        total = total
            .checked_add(list.instances(kind).len())
            .ok_or(ProceduralSceneError::InstanceLimit)?;
    }
    if total > MAX_PROCEDURAL_INSTANCES {
        return Err(ProceduralSceneError::InstanceLimit);
    }
    Ok(MeshKind::ALL
        .iter()
        .filter(|&&kind| !list.instances(kind).is_empty())
        .count()
        + usize::from(!list.lines.is_empty())
        + surfaces::surface_draws(list).0
        + hulls::hull_draws(list))
}

pub(crate) fn validate_procedural_list(
    list: &RenderList3D,
    hdr: bool,
) -> Result<usize, ProceduralSceneError> {
    let draws = procedural_draw_count(list)?;
    if list.surfaces.iter().any(|s| !s.params.iter().all(|v| v.is_finite() && v.abs() <= 1e6)) || !list.time.is_finite() {
        return Err(ProceduralSceneError::InvalidInstance);
    }
    // Surface and hull instances follow the same rules as the built-in ones.
    let all = MeshKind::ALL
        .iter()
        .flat_map(|&kind| list.instances(kind).iter())
        .chain(list.surfaces.iter().map(|s| &s.instance))
        .chain(list.hulls.iter().map(|h| &h.instance));
    {
        for instance in all {
            let norm = dot(
                [instance.rot[0], instance.rot[1], instance.rot[2]],
                [instance.rot[0], instance.rot[1], instance.rot[2]],
            ) + instance.rot[3] * instance.rot[3];
            if !bytemuck::cast_slice::<Instance3D, f32>(std::slice::from_ref(instance))
                .iter()
                .all(|v| v.is_finite() && v.abs() <= 1e6)
                || !instance.scale.iter().all(|&v| v >= 1e-6)
                || (norm - 1.0).abs() > 1e-3
                || instance.half_length < 0.0
                || !instance
                    .color
                    .iter()
                    .chain(&instance.material[..3])
                    .all(|&v| (0.0..=1e4).contains(&v))
            {
                return Err(ProceduralSceneError::InvalidInstance);
            }
        }
    }
    for line in &list.lines {
        if !bytemuck::cast_slice::<LineInstance3D, f32>(std::slice::from_ref(line))
            .iter()
            .all(|v| v.is_finite() && v.abs() <= 1e6)
            || !(0.0..=4096.0).contains(&line.width)
            || (!line.color[..3]
                .iter()
                .all(|&v| (0.0..=if hdr { 65504.0 } else { 1.0 }).contains(&v))
                || !(0.0..=1.0).contains(&line.color[3]))
        {
            return Err(ProceduralSceneError::InvalidInstance);
        }
    }
    Ok(draws)
}

impl<B: Rhi> Renderer3D<B> {
    pub(crate) fn composed_draw_count(
        &self,
        list: &RenderList3D,
    ) -> Result<usize, ProceduralSceneError> {
        if self.samples != 1 {
            return Err(ProceduralSceneError::Multisampling);
        }
        procedural_draw_count(list)
    }

    /// CPU-only validation and preparation; no retained cache or statistics changes.
    #[allow(clippy::too_many_arguments)] // The coordinator's per-frame camera, light and culling inputs.
    pub(crate) fn prepare_composed(
        &self,
        list: &RenderList3D,
        camera: &Camera3D,
        size: (u32, u32),
        lighting: &Lighting,
        point: &PointLightSettings,
        shadow: Option<&crate::shared_shadow::PreparedShadow>,
        culling: crate::Culling,
    ) -> Result<PreparedProcedural, ProceduralSceneError> {
        self.composed_draw_count(list)?;
        validate_procedural_list(list, self.format == TextureFormat::Rgba16Float)?;
        let mut first = 0;
        let ranges = std::array::from_fn(|index| {
            let count = list.instances(MeshKind::ALL[index]).len() as u32;
            let range = first..first + count;
            first += count;
            range
        });
        // The coordinator validates common camera/light data first. Its lighting
        // is authoritative; the standalone list's light/clear settings are ignored.
        let mut globals = self.globals(camera, size, lighting, &Mat4::IDENTITY);
        globals.viewport[3] = list.time;
        globals.shadow = [0.0; 4];
        globals.params[0] = 0.0;
        if let Some(ready) = shadow {
            globals.light_vp = ready.matrix.0;
            globals.shadow = ready.params;
            // A frame whose only shadows are spot shadows has no sun cascade to read.
            globals.params[0] = if ready.cascades.is_empty() { 0.0 } else { 1.0 };
        }
        if let Some(light) = point.point_light {
            globals.point_position_range = [
                light.position[0],
                light.position[1],
                light.position[2],
                light.range,
            ];
            globals.point_color_intensity = [
                light.color[0],
                light.color[1],
                light.color[2],
                light.intensity,
            ];
        }
        let all = MeshKind::ALL.map(|kind| list.instances(kind));
        let (visible, ordered, surface_shown, hull_shown) = if culling.frustum || culling.occlusion {
            let view = crate::visibility::View { view_proj: globals.view_proj, eye: camera.eye, forward: camera.forward() };
            // Surface shader shapes and hulls are tested like the built-in ones; only the built-in boxes and planes occlude.
            let culler = crate::visibility::Culler::new(view, culling, all);
            let (ordered, visible) = crate::visibility::partition_with(&culler, all);
            let shown = list.surfaces.iter().map(|s| culler.shows(s.instance.pos, crate::visibility::bounding_radius(s.kind, &s.instance))).collect();
            let hulls = list.hulls.iter().map(|h| self.hulls.shows(&culler, h)).collect();
            (visible, Some(ordered), Some(shown), Some(hulls))
        } else {
            (all.map(|i| i.len() as u32), None, None, None)
        };
        Ok(PreparedProcedural {
            globals,
            ranges,
            visible,
            ordered,
            surface_shown,
            hull_shown,
            lines: list.lines.len() as u32,
            stats: FrameStats {
                culled_instances: u64::from(first) - visible.iter().map(|&v| u64::from(v)).sum::<u64>(),
                mesh_instances: u64::from(first) + list.hulls.len() as u64,
                line_instances: list.lines.len() as u64,
                msaa_samples: 1,
                ..FrameStats::default()
            },
        })
    }

    pub(crate) fn write_composed(
        &mut self,
        list: &RenderList3D,
        prepared: &mut PreparedProcedural,
    ) {
        let clock = CpuClock::start();
        let mut surface_stats = FrameStats::default();
        self.prepare_surfaces(list, prepared.surface_shown.as_deref(), &mut surface_stats);
        let rhi = &self.rhi;
        self.hulls.clear_draws();
        let stats = &mut prepared.stats;
        stats.culled_instances += surface_stats.culled_instances;
        stats.upload_calls += surface_stats.upload_calls;
        stats.upload_bytes += surface_stats.upload_bytes;
        stats.buffer_reallocations += surface_stats.buffer_reallocations;
        stats.upload(rhi, &self.globals, 0, bytemuck::bytes_of(&prepared.globals));
        if stats.mesh_instances > 0 {
            stats.buffer_reallocations +=
                u32::from(self.instances.reserve(rhi, stats.mesh_instances as usize));
            for kind in MeshKind::ALL {
                let instances = prepared.ordered.as_ref().map_or(list.instances(kind), |o| &o[kind as usize][..]);
                if !instances.is_empty() {
                    stats.upload(
                        rhi,
                        &self.instances.buffer,
                        u64::from(prepared.ranges[kind as usize].start)
                            * std::mem::size_of::<Instance3D>() as u64,
                        bytemuck::cast_slice(instances),
                    );
                }
            }
            let first = prepared.ranges[MeshKind::Plane as usize].end;
            self.hulls.upload(rhi, &self.instances.buffer, first, &list.hulls, prepared.hull_shown.as_deref(), stats);
        }
        if prepared.lines > 0 {
            stats.buffer_reallocations += u32::from(self.lines.reserve(rhi, list.lines.len()));
            stats.upload(
                rhi,
                &self.lines.buffer,
                0,
                bytemuck::cast_slice(&list.lines),
            );
        }
        stats.cpu_prepare_time = clock.elapsed();
    }

    pub(crate) fn encode_composed(
        &self,
        prepared: &mut PreparedProcedural,
        encoder: &mut B::Encoder,
        color: &ColorAttachment<'_, B>,
        depth: &DepthAttachment<'_, B>,
    ) {
        let clock = CpuClock::start();
        let mut commands = Vec::with_capacity(16);
        if prepared.stats.mesh_instances > 0 {
            commands.extend([
                Command::SetPipeline(&self.main_pipeline),
                Command::SetBindGroup(
                    0,
                    if prepared.globals.params[0] > 0.5 {
                        &self
                            .composed_main_bind
                            .as_ref()
                            .expect("shared map bound")
                            .1
                    } else {
                        &self.main_bind
                    },
                ),
                Command::SetVertexBuffer(0, &self.mesh_vertices),
                Command::SetVertexBuffer(1, &self.instances.buffer),
                Command::SetIndexBuffer(&self.mesh_indices),
            ]);
            for kind in MeshKind::ALL {
                // Culled instances sit after the visible ones; only the shadow pass draws them.
                let start = prepared.ranges[kind as usize].start;
                let instances = start..start + prepared.visible[kind as usize];
                if !instances.is_empty() {
                    let (indices, base_vertex) = self.mesh_ranges[kind as usize].clone();
                    prepared.stats.main.draw(instances.end - instances.start);
                    commands.push(Command::DrawIndexed {
                        indices,
                        base_vertex,
                        instances,
                    });
                }
            }
            self.hulls.commands(&mut commands, &mut prepared.stats.main, true);
        }
        self.surface_main_commands(prepared.globals.params[0] > 0.5, &mut commands, &mut prepared.stats.main);
        if prepared.lines > 0 {
            commands.extend([
                Command::SetPipeline(&self.line_pipeline),
                Command::SetBindGroup(0, &self.line_bind),
                Command::SetVertexBuffer(0, &self.lines.buffer),
                Command::Draw {
                    vertices: 0..6,
                    instances: 0..prepared.lines,
                },
            ]);
            prepared.stats.main.draw(prepared.lines);
        }
        self.rhi.encode_pass(
            encoder,
            "composed procedural geometry",
            Some(color),
            Some(depth),
            &commands,
        );
        prepared.stats.main.passes = 1;
        prepared.stats.cpu_encode_time = clock.elapsed();
    }

    /// Writes the frame's globals again with a shadow cascade's matrix, which the casters read.
    pub(crate) fn write_shadow_matrix(&self, prepared: &PreparedProcedural, light_vp: [[f32; 4]; 4]) {
        let mut globals = prepared.globals;
        globals.light_vp = light_vp;
        self.rhi.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
    }

    pub(crate) fn bind_shared_shadow(&mut self, map: &crate::shared_shadow::SharedShadow<B>) {
        self.bind_surfaces_to_shared_shadow(map);
        if self
            .composed_main_bind
            .as_ref()
            .is_none_or(|(id, _)| *id != map.id)
        {
            self.composed_main_bind = Some((
                map.id,
                self.rhi.create_bind_group(
                    &self.main_pipeline,
                    0,
                    &[
                        Binding::Uniform {
                            binding: 0,
                            buffer: &self.globals,
                        },
                        Binding::Texture {
                            binding: 1,
                            view: &map.view,
                        },
                        Binding::Sampler {
                            binding: 2,
                            sampler: &map.sampler,
                        },
                        Binding::Uniform {
                            binding: 3,
                            buffer: &map.cascades,
                        },
                        Binding::Texture {
                            binding: 4,
                            view: &map.spot_view,
                        },
                    ],
                ),
            ));
        }
    }
    pub(crate) fn composed_shadow_commands<'a>(
        &'a self,
        ready: &mut PreparedProcedural,
        commands: &mut Vec<Command<'a, B>>,
    ) {
        commands.extend([
            Command::SetPipeline(&self.shadow_pipeline),
            Command::SetBindGroup(0, &self.composed_shadow_bind),
            Command::SetVertexBuffer(0, &self.mesh_vertices),
            Command::SetVertexBuffer(1, &self.instances.buffer),
            Command::SetIndexBuffer(&self.mesh_indices),
        ]);
        for kind in [MeshKind::Sphere, MeshKind::Box, MeshKind::Capsule] {
            let instances = ready.ranges[kind as usize].clone();
            if !instances.is_empty() {
                let (indices, base_vertex) = self.mesh_ranges[kind as usize].clone();
                ready.stats.shadow.draw(instances.end - instances.start);
                commands.push(Command::DrawIndexed {
                    indices,
                    base_vertex,
                    instances,
                });
            }
        }
        self.hulls.commands(commands, &mut ready.stats.shadow, false);
        self.surface_shadow_commands(&self.composed_shadow_bind, commands, &mut ready.stats.shadow);
        ready.stats.shadow.passes = 1;
    }

    pub(crate) fn commit_composed(&mut self, prepared: PreparedProcedural) {
        self.last_frame_stats = prepared.stats;
        let spheres = &prepared.ranges[MeshKind::Sphere as usize];
        self.last_sphere_lod_stats = SphereLodStats3D {
            near_instances: spheres.end - spheres.start,
            main_draw_calls: u32::from(!spheres.is_empty()),
            shadow_draw_calls: u32::from(prepared.globals.params[0] > 0.5 && !spheres.is_empty()),
            shadow_index_invocations: if prepared.globals.params[0] > 0.5 {
                u64::from(spheres.end - spheres.start)
                    * self.mesh_ranges[MeshKind::Sphere as usize].0.len() as u64
            } else {
                0
            },
            main_index_invocations: u64::from(spheres.end - spheres.start)
                * self.mesh_ranges[MeshKind::Sphere as usize].0.len() as u64,
            upload_calls: u32::from(!spheres.is_empty()),
            upload_bytes: u64::from(spheres.end - spheres.start)
                * std::mem::size_of::<Instance3D>() as u64,
            ..Default::default()
        };
    }
}
