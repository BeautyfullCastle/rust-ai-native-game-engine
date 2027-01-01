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
@group(0) @binding(3) var repeating_sampler: sampler;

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
    // How many images lie beside and below each other; 0 stretches one.
    @location(5) repeat: vec2<f32>,
};

struct PictureOut {
    @builtin(position) position: vec4<f32>,
    // Counted in images from the top left corner.
    @location(0) at: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) uv: vec4<f32>,
    @location(3) @interpolate(flat) repeats: f32,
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
    let repeats = in.repeat.x > 0.0;
    out.at = vec2<f32>(corner.x * 0.5 + 0.5, 0.5 - corner.y * 0.5) * select(vec2<f32>(1.0), in.repeat, repeats);
    out.color = in.color;
    out.uv = in.uv;
    out.repeats = select(0.0, 1.0, repeats);
    return out;
}

@fragment
fn fs_picture(in: PictureOut) -> @location(0) vec4<f32> {
    // From the place that does not jump back at the edge of each image.
    let span = in.uv.zw - in.uv.xy;
    let dx = dpdx(in.at) * span;
    let dy = dpdy(in.at) * span;
    let cell = vec4<f32>(min(in.uv.xy, in.uv.zw), max(in.uv.xy, in.uv.zw));
    let repeats = in.repeats > 0.5;
    // Filtering reads half a pixel of the used level around the point. Stay that far inside the cell, so
    // that the neighbors on the sheet do not show at its edge.
    let size = vec2<f32>(textureDimensions(image));
    let texels = max(1.0, max(length(dx * size), length(dy * size)));
    let inset = min(vec2<f32>(0.5 * exp2(ceil(log2(texels)))) / size, (cell.zw - cell.xy) * 0.5);
    let place = in.uv.xy + select(in.at, fract(in.at), repeats) * span;
    let uv = clamp(place, cell.xy + inset, cell.zw - inset);
    var sample: vec4<f32>;
    if (repeats && all(cell == vec4<f32>(0.0, 0.0, 1.0, 1.0))) {
        // A whole image goes over into the next one without a seam. A cell would show its neighbors on the sheet.
        sample = textureSampleGrad(image, repeating_sampler, place, dx, dy);
    } else {
        sample = textureSampleGrad(image, image_sampler, uv, dx, dy);
    }
    return vec4<f32>(sample.rgb / max(sample.a, 1.0 / 255.0), sample.a) * in.color;
}
