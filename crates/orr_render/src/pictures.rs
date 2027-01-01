//! The images of the 2D renderer: what [`crate::list::PictureItem`]s show.

use std::collections::BTreeMap;
use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use orr_rhi::{
    Binding, Blend, Command, PipelineDesc, Rhi, SamplerDesc, TextureFormat, VertexAttr, VertexFormat, VertexLayout, VertexStep,
};

use crate::list::PictureItem;
use crate::renderer::Growing;
use crate::stats::FrameStats;
use crate::surface::TextureKind;
use crate::surface_texture::{linear_to_srgb, srgb_to_linear, GpuTexture, SurfaceTexture};

/// Largest width and height of an image, in pixels.
pub const MAX_PICTURE_SIZE: u32 = crate::surface_texture::MAX_SURFACE_TEXTURE_SIZE;

/// An image for [`crate::Renderer::set_image`], with its smaller levels.
#[derive(Clone, Debug, PartialEq)]
pub struct PictureImage {
    /// The colors are multiplied by the alpha (in linear light), so that the color of a clear pixel does not
    /// leak into its neighbors when the image is filtered. The shader divides them again.
    texture: SurfaceTexture,
    smooth: bool,
}

impl PictureImage {
    /// `rgba`: straight-alpha sRGB pixels in rows from top to bottom. A `smooth` image is filtered when it is drawn
    /// larger or smaller; otherwise its pixels stay sharp squares, as pixel art wants.
    pub fn from_rgba8(width: u32, height: u32, rgba: &[u8], smooth: bool) -> Result<Self, String> {
        if width == 0 || height == 0 || width > MAX_PICTURE_SIZE || height > MAX_PICTURE_SIZE {
            return Err(format!("the picture is {width}x{height}; a side has 1 to {MAX_PICTURE_SIZE} pixels"));
        }
        let mut pixels = rgba.to_vec();
        for pixel in pixels.chunks_exact_mut(4).filter(|p| p[3] < 255) {
            let alpha = f32::from(pixel[3]) / 255.0;
            for channel in &mut pixel[..3] {
                *channel = linear_to_srgb(srgb_to_linear(*channel) * alpha);
            }
        }
        Ok(Self { texture: SurfaceTexture::from_rgba8(TextureKind::Color, width, height, &pixels)?, smooth })
    }

    /// Width and height in pixels.
    pub fn size(&self) -> (u32, u32) {
        self.texture.size()
    }

    /// The pixels for a surface shader ([`crate::Renderer3D::add_texture`]): colors multiplied by the alpha.
    pub fn surface_texture(&self) -> &SurfaceTexture {
        &self.texture
    }

    /// Whether it is filtered when it is drawn larger.
    pub fn is_smooth(&self) -> bool {
        self.smooth
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    center: [f32; 2],
    half_size: [f32; 2],
    uv: [f32; 4],
    color: [f32; 4],
    rot: f32,
    /// How many images fit beside and below each other; 0 stretches one.
    repeat: [f32; 2],
}

const ATTRS: [VertexAttr; 6] = [
    VertexAttr { location: 0, format: VertexFormat::Float32x2, offset: 0 },
    VertexAttr { location: 1, format: VertexFormat::Float32x2, offset: 8 },
    VertexAttr { location: 2, format: VertexFormat::Float32x4, offset: 16 },
    VertexAttr { location: 3, format: VertexFormat::Float32x4, offset: 32 },
    VertexAttr { location: 4, format: VertexFormat::Float32, offset: 48 },
    VertexAttr { location: 5, format: VertexFormat::Float32x2, offset: 52 },
];

struct GpuImage<B: Rhi> {
    _texture: GpuTexture<B>,
    bind: B::BindGroup,
    size: (u32, u32),
}

/// Pictures of one image that follow each other, drawn with one call.
pub(crate) struct Run {
    /// How many shapes are drawn before it.
    pub above: u32,
    pub instances: Range<u32>,
    image: usize,
}

/// The images of one renderer and the pictures of its current frame.
pub(crate) struct Pictures<B: Rhi> {
    pipeline: B::Pipeline,
    /// The first one stands in for every name that is not there.
    images: Vec<GpuImage<B>>,
    names: BTreeMap<String, usize>,
    buffer: Growing<B>,
    instances: Vec<Instance>,
    runs: Vec<Run>,
}

impl<B: Rhi> Pictures<B> {
    /// `globals`: the uniform buffer of the shapes, which starts with the camera.
    pub fn new(rhi: &B, format: TextureFormat, globals: &B::Buffer) -> Self {
        let shader = rhi.create_shader("orr_render pictures", include_str!("shader_picture.wgsl"));
        let layout = VertexLayout { stride: std::mem::size_of::<Instance>() as u64, step: VertexStep::Instance, attrs: &ATTRS };
        let pipeline = rhi.create_pipeline(&PipelineDesc::<B>::color("2d pictures", &shader, ("vs_picture", "fs_picture"), &[layout], format, Blend::Alpha));
        let mut pictures = Self {
            pipeline,
            images: Vec::new(),
            names: BTreeMap::new(),
            buffer: Growing::new(rhi, "picture instances", std::mem::size_of::<Instance>()),
            instances: Vec::new(),
            runs: Vec::new(),
        };
        let missing = PictureImage { texture: SurfaceTexture::solid(TextureKind::Color, [1.0, 0.0, 1.0, 1.0]), smooth: false };
        let missing = pictures.upload(rhi, globals, &missing);
        pictures.images.push(missing);
        pictures
    }

    fn upload(&self, rhi: &B, globals: &B::Buffer, image: &PictureImage) -> GpuImage<B> {
        let texture = GpuTexture::upload(rhi, &image.texture);
        let [sampler, repeating] = [false, true].map(|repeat| rhi.create_sampler(&SamplerDesc { linear: image.smooth, compare: false, repeat, mipmaps: image.smooth }));
        let bind = rhi.create_bind_group(
            &self.pipeline,
            0,
            &[
                Binding::Uniform { binding: 0, buffer: globals },
                Binding::Texture { binding: 1, view: &texture.view },
                Binding::Sampler { binding: 2, sampler: &sampler },
                Binding::Sampler { binding: 3, sampler: &repeating },
            ],
        );
        GpuImage { _texture: texture, bind, size: image.size() }
    }

    pub fn set(&mut self, rhi: &B, globals: &B::Buffer, name: &str, image: &PictureImage) {
        let image = self.upload(rhi, globals, image);
        match self.names.get(name) {
            Some(&at) => self.images[at] = image,
            None => {
                self.names.insert(name.to_string(), self.images.len());
                self.images.push(image);
            }
        }
    }

    /// Uploads the pictures of a frame that has `shapes` shapes.
    pub fn prepare(&mut self, rhi: &B, items: &[PictureItem], shapes: u32, stats: &mut FrameStats) {
        self.instances.clear();
        self.runs.clear();
        for item in items {
            let image = self.names.get(item.picture.image).copied().unwrap_or(0);
            let proportions = height_per_width(self.images[image].size, item.picture.grid);
            let half_size = [item.half_size[0], if item.half_size[1] > 0.0 { item.half_size[1] } else { item.half_size[0] * proportions }];
            let repeat = repeat(half_size, item.picture.tile, proportions);
            let at = self.instances.len() as u32;
            self.instances.push(Instance { center: item.center, half_size, uv: item.picture.uv(), color: item.color, rot: item.rot, repeat });
            let above = item.above.min(shapes);
            match self.runs.last_mut() {
                Some(run) if run.image == image && run.above == above => run.instances.end = at + 1,
                _ => self.runs.push(Run { above, instances: at..at + 1, image }),
            }
        }
        stats.buffer_reallocations += u32::from(self.buffer.reserve(rhi, self.instances.len()));
        stats.upload(rhi, &self.buffer.buffer, 0, bytemuck::cast_slice(&self.instances));
    }

    /// What [`Pictures::prepare`] made of the frame, in drawing order.
    pub fn runs(&self) -> &[Run] {
        &self.runs
    }

    pub fn draw<'a>(&'a self, run: &Run, commands: &mut Vec<Command<'a, B>>) {
        commands.push(Command::SetPipeline(&self.pipeline));
        commands.push(Command::SetBindGroup(0, &self.images[run.image].bind));
        commands.push(Command::SetVertexBuffer(0, &self.buffer.buffer));
        commands.push(Command::Draw { vertices: 0..6, instances: run.instances.clone() });
    }
}

/// How many tiles of the width `tile` fit into a rectangle; 0 for a picture that does not repeat.
fn repeat(half_size: [f32; 2], tile: f32, height_per_width: f32) -> [f32; 2] {
    // A tile smaller than this is a mistake, and the numbers of the shader must stay finite.
    if !tile.is_finite() || tile < 1e-3 {
        return [0.0; 2];
    }
    [2.0 * half_size[0] / tile, 2.0 * half_size[1] / (tile * height_per_width)]
}

/// The proportions of one cell of a sheet of `size` pixels.
fn height_per_width(size: (u32, u32), grid: [u16; 2]) -> f32 {
    (size.1 as f32 / f32::from(grid[1].max(1))) / (size.0 as f32 / f32::from(grid[0].max(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_keeps_its_proportions() {
        assert_eq!(height_per_width((64, 32), [1, 1]), 0.5);
        assert_eq!(height_per_width((64, 32), [4, 1]), 2.0);
    }

    #[test]
    fn tiles_keep_their_proportions_and_a_broken_width_does_not_repeat() {
        assert_eq!(repeat([4.0, 1.0], 2.0, 0.5), [4.0, 2.0]);
        for tile in [0.0, -1.0, 1e-9, f32::NAN, f32::INFINITY] {
            assert_eq!(repeat([4.0, 1.0], tile, 0.5), [0.0; 2], "{tile}");
        }
    }

    #[test]
    fn an_image_is_refused_with_its_size() {
        assert!(PictureImage::from_rgba8(1, 1, &[1, 2, 3, 4], true).is_ok());
        assert!(PictureImage::from_rgba8(0, 1, &[], true).is_err());
        assert!(PictureImage::from_rgba8(2, 1, &[0; 4], true).is_err(), "too few bytes");
        let error = PictureImage::from_rgba8(MAX_PICTURE_SIZE + 1, 1, &[], true).unwrap_err();
        assert!(error.contains("2049x1") && error.contains("2048"), "{error}");
    }
}
