//! Convex hull meshes: uploaded once per set, then drawn instanced with the
//! pipelines and the instance buffer of the built-in shapes.

use super::Renderer3D;
#[cfg(feature = "imported-scene")]
use crate::list3d::RenderList3D;
use crate::list3d::{HullInstance, Instance3D};
use crate::mesh::{Mesh, Vertex3};
use crate::stats::{FrameStats, PassStats};
use orr_rhi::{BufferDesc, BufferUsage, Command, Rhi};

/// The meshes of every hull in one vertex and one index buffer.
struct Buffers<B: Rhi> {
    vertices: B::Buffer,
    indices: B::Buffer,
    /// Index range of each hull.
    ranges: Vec<std::ops::Range<u32>>,
    /// Distance from each hull's origin to its farthest vertex, which culling tests.
    #[cfg(feature = "imported-scene")]
    radii: Vec<f32>,
}

/// The instanced draw of one hull.
pub(super) struct HullDraw {
    hull: u32,
    instances: std::ops::Range<u32>,
    /// How many instances at the start the main pass draws; culled ones follow them.
    shown: u32,
}

pub(super) struct Hulls<B: Rhi> {
    buffers: Option<Buffers<B>>,
    /// The frame's instances, grouped by hull.
    packed: Vec<Instance3D>,
    order: Vec<u32>,
    draws: Vec<HullDraw>,
}

impl<B: Rhi> Default for Hulls<B> {
    fn default() -> Self {
        Self { buffers: None, packed: Vec::new(), order: Vec::new(), draws: Vec::new() }
    }
}

impl<B: Rhi> Hulls<B> {
    pub(super) fn clear_draws(&mut self) {
        self.draws.clear();
    }

    /// Whether `list[i]` has a mesh to draw.
    fn drawn(&self, list: &[HullInstance], i: u32) -> bool {
        self.buffers.as_ref().and_then(|b| b.ranges.get(list[i as usize].hull as usize)).is_some_and(|r| !r.is_empty())
    }

    /// Fills `order` with the indices of the instances to draw, grouped by hull with the shown ones
    /// first, and `draws` with one draw per hull. `first` is the instance buffer index of `order[0]`.
    pub(super) fn group(&self, list: &[HullInstance], shown: impl Fn(u32) -> bool, first: u32, order: &mut Vec<u32>, draws: &mut Vec<HullDraw>) {
        order.clear();
        order.extend((0..list.len() as u32).filter(|&i| self.drawn(list, i)));
        order.sort_by_key(|&i| (list[i as usize].hull, !shown(i)));
        draws.clear();
        for (at, &i) in (first..).zip(order.iter()) {
            let hull = list[i as usize].hull;
            match draws.last_mut() {
                Some(draw) if draw.hull == hull => draw.instances.end = at + 1,
                _ => draws.push(HullDraw { hull, instances: at..at + 1, shown: 0 }),
            }
            if shown(i) {
                draws.last_mut().expect("pushed above").shown += 1;
            }
        }
    }

    /// Writes the hull instances to `buffer` from instance `first` on. Hulls without a mesh are left out,
    /// and the main pass also leaves out those `shown` marks as culled; `None` keeps all.
    pub(super) fn upload(&mut self, rhi: &B, buffer: &B::Buffer, first: u32, list: &[HullInstance], shown: Option<&[bool]>, stats: &mut FrameStats) {
        if list.is_empty() {
            return;
        }
        let (mut order, mut draws) = (std::mem::take(&mut self.order), std::mem::take(&mut self.draws));
        self.group(list, |i| shown.is_none_or(|shown| shown[i as usize]), first, &mut order, &mut draws);
        stats.mesh_instances -= (list.len() - order.len()) as u64;
        stats.culled_instances += draws.iter().map(|d| u64::from(d.instances.end - d.instances.start - d.shown)).sum::<u64>();
        self.packed.clear();
        self.packed.extend(order.iter().map(|&i| list[i as usize].instance));
        if !self.packed.is_empty() {
            let offset = u64::from(first) * std::mem::size_of::<Instance3D>() as u64;
            stats.upload(rhi, buffer, offset, bytemuck::cast_slice(&self.packed));
        }
        (self.order, self.draws) = (order, draws);
    }

    /// Draws the uploaded instances, without the culled ones when `shown_only`.
    /// The pipeline, bind group and instance buffer are already bound.
    pub(super) fn commands<'a>(&'a self, commands: &mut Vec<Command<'a, B>>, pass: &mut PassStats, shown_only: bool) {
        self.bind_meshes(&self.draws, commands);
        for draw in &self.draws {
            let end = if shown_only { draw.instances.start + draw.shown } else { draw.instances.end };
            if end > draw.instances.start {
                pass.draw(end - draw.instances.start);
                commands.push(self.draw_command(draw.hull, draw.instances.start..end));
            }
        }
    }

    /// Draws every instance of `draws` with the bound pipeline and instance buffers.
    #[cfg(feature = "imported-scene")]
    pub(super) fn all_commands<'a>(&'a self, draws: &[HullDraw], commands: &mut Vec<Command<'a, B>>) {
        self.bind_meshes(draws, commands);
        commands.extend(draws.iter().map(|draw| self.draw_command(draw.hull, draw.instances.clone())));
    }

    fn bind_meshes<'a>(&'a self, draws: &[HullDraw], commands: &mut Vec<Command<'a, B>>) {
        if let Some(buffers) = self.buffers.as_ref().filter(|_| !draws.is_empty()) {
            commands.push(Command::SetVertexBuffer(0, &buffers.vertices));
            commands.push(Command::SetIndexBuffer(&buffers.indices));
        }
    }

    fn draw_command<'a>(&self, hull: u32, instances: std::ops::Range<u32>) -> Command<'a, B> {
        let indices = self.buffers.as_ref().expect("a draw has a mesh").ranges[hull as usize].clone();
        Command::DrawIndexed { indices, base_vertex: 0, instances }
    }

    /// Whether the culler keeps `item`. A hull without a mesh is kept: it is left out later.
    #[cfg(feature = "imported-scene")]
    pub(super) fn shows(&self, culler: &crate::visibility::Culler, item: &HullInstance) -> bool {
        let [x, y, z] = item.instance.scale;
        self.buffers
            .as_ref()
            .and_then(|b| b.radii.get(item.hull as usize))
            .is_none_or(|radius| culler.shows(item.instance.pos, radius * x.max(y).max(z)))
    }
}

/// Draw calls a list's hulls need at most: one per hull index, also for one without a mesh.
#[cfg(feature = "imported-scene")]
pub(crate) fn hull_draws(list: &RenderList3D) -> usize {
    let mut hulls: Vec<u32> = list.hulls.iter().map(|h| h.hull).collect();
    hulls.sort_unstable();
    hulls.dedup();
    hulls.len()
}

impl<B: Rhi> Renderer3D<B> {
    /// Uploads the meshes that [`crate::RenderList3D::hull`] draws by index,
    /// replacing any set before. Call once when the hulls are loaded, not every
    /// frame. See [`crate::mesh::convex`] for the meshes.
    pub fn set_hull_meshes(&mut self, meshes: &[Mesh]) {
        let mut vertices: Vec<Vertex3> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        let mut ranges = Vec::with_capacity(meshes.len());
        for mesh in meshes {
            // WebGL2 has no base-vertex indexed instancing, so the base is added here.
            let base = vertices.len() as u32;
            let first = indices.len() as u32;
            vertices.extend_from_slice(&mesh.vertices);
            indices.extend(mesh.indices.iter().map(|index| base + index));
            ranges.push(first..indices.len() as u32);
        }
        self.hulls.draws.clear();
        self.hulls.buffers = (!indices.is_empty()).then(|| {
            let buffer = |label: &str, bytes: &[u8], usage: BufferUsage| {
                let buffer = self.rhi.create_buffer(&BufferDesc { label, size: bytes.len() as u64, usage: usage | BufferUsage::COPY_DST });
                self.rhi.write_buffer(&buffer, 0, bytes);
                buffer
            };
            Buffers {
                vertices: buffer("hull vertices", bytemuck::cast_slice(&vertices), BufferUsage::VERTEX),
                indices: buffer("hull indices", bytemuck::cast_slice(&indices), BufferUsage::INDEX),
                ranges,
                #[cfg(feature = "imported-scene")]
                radii: meshes.iter().map(radius).collect(),
            }
        });
    }
}

#[cfg(feature = "imported-scene")]
fn radius(mesh: &Mesh) -> f32 {
    mesh.vertices.iter().map(|v| crate::math3::dot(v.pos, v.pos)).fold(0.0, f32::max).sqrt()
}
