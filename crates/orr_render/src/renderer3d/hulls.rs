//! Convex hull meshes: uploaded once per set, then drawn instanced with the
//! pipelines and the instance buffer of the built-in shapes.

use super::Renderer3D;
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
}

pub(super) struct Hulls<B: Rhi> {
    buffers: Option<Buffers<B>>,
    /// The frame's instances, grouped by hull.
    packed: Vec<Instance3D>,
    order: Vec<u32>,
    /// Hull and instance range of each draw of the frame.
    draws: Vec<(u32, std::ops::Range<u32>)>,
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

    /// Writes the hull instances to `buffer` from instance `first` on. Hulls without a mesh are left out.
    pub(super) fn upload(&mut self, rhi: &B, buffer: &B::Buffer, first: u32, list: &[HullInstance], stats: &mut FrameStats) {
        if list.is_empty() {
            return;
        }
        let ranges: &[std::ops::Range<u32>] = self.buffers.as_ref().map_or(&[], |b| &b.ranges);
        let drawn = |hull: u32| ranges.get(hull as usize).is_some_and(|r| !r.is_empty());
        self.order.clear();
        self.order.extend((0..list.len() as u32).filter(|&i| drawn(list[i as usize].hull)));
        stats.mesh_instances -= (list.len() - self.order.len()) as u64;
        self.order.sort_by_key(|&i| list[i as usize].hull);
        self.packed.clear();
        for &i in &self.order {
            let item = &list[i as usize];
            let at = first + self.packed.len() as u32;
            match self.draws.last_mut() {
                Some((hull, range)) if *hull == item.hull => range.end = at + 1,
                _ => self.draws.push((item.hull, at..at + 1)),
            }
            self.packed.push(item.instance);
        }
        if !self.packed.is_empty() {
            let offset = u64::from(first) * std::mem::size_of::<Instance3D>() as u64;
            stats.upload(rhi, buffer, offset, bytemuck::cast_slice(&self.packed));
        }
    }

    /// Draws the uploaded instances. The pipeline, bind group and instance buffer are already bound.
    pub(super) fn commands<'a>(&'a self, commands: &mut Vec<Command<'a, B>>, pass: &mut PassStats) {
        let Some(buffers) = self.buffers.as_ref().filter(|_| !self.draws.is_empty()) else { return };
        commands.push(Command::SetVertexBuffer(0, &buffers.vertices));
        commands.push(Command::SetIndexBuffer(&buffers.indices));
        for (hull, instances) in &self.draws {
            pass.draw(instances.end - instances.start);
            let indices = buffers.ranges[*hull as usize].clone();
            commands.push(Command::DrawIndexed { indices, base_vertex: 0, instances: instances.clone() });
        }
    }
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
            }
        });
    }
}
