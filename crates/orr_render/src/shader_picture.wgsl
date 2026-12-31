// Images of the 2D pass: one instanced quad each, turned by the instance angle.
// The texture holds colors multiplied by their alpha (see `pictures.rs`).

// The start of the uniform buffer that the shapes use.
struct Globals {
    center: vec2<f32>,
    scale: vec2<f32>,
};
@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var image: texture_2d<f32>;
@group(0) @binding(2) var image_sampler: sampler;

var<private> corners: array<vec2<f32>, 6> = array<vec2<f32>, 6>(
    vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
);

struct PictureIn {
    @builtin(vertex_index) vertex: u32,
    @location(0) center: vec2<f32>,
    @location(1) half_size: vec2<f32>,
    // Left, top, right, bottom. A mirrored side is swapped.
    @location(2) uv: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) rot: f32,
};

struct PictureOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) cell: vec4<f32>,
};

@vertex
fn vs_picture(in: PictureIn) -> PictureOut {
    let corner = corners[in.vertex];
    let offset = corner * in.half_size;
    let c = cos(in.rot);
    let s = sin(in.rot);
    let world = in.center + vec2<f32>(c * offset.x - s * offset.y, s * offset.x + c * offset.y);
    var out: PictureOut;
    out.position = vec4<f32>((world - globals.center) * globals.scale, 0.0, 1.0);
    // The rows of the image run down, world y runs up.
    out.uv = mix(in.uv.xy, in.uv.zw, vec2<f32>(corner.x * 0.5 + 0.5, 0.5 - corner.y * 0.5));
    out.color = in.color;
    out.cell = vec4<f32>(min(in.uv.xy, in.uv.zw), max(in.uv.xy, in.uv.zw));
    return out;
}

@fragment
fn fs_picture(in: PictureOut) -> @location(0) vec4<f32> {
    let dx = dpdx(in.uv);
    let dy = dpdy(in.uv);
    // Filtering reads half a pixel of the used level around the point. Stay that far inside the cell, so
    // that the neighbors on the sheet do not show at its edge.
    let size = vec2<f32>(textureDimensions(image));
    let texels = max(1.0, max(length(dx * size), length(dy * size)));
    let inset = min(vec2<f32>(0.5 * exp2(ceil(log2(texels)))) / size, (in.cell.zw - in.cell.xy) * 0.5);
    let uv = clamp(in.uv, in.cell.xy + inset, in.cell.zw - inset);
    let sample = textureSampleGrad(image, image_sampler, uv, dx, dy);
    return vec4<f32>(sample.rgb / max(sample.a, 1.0 / 255.0), sample.a) * in.color;
}
