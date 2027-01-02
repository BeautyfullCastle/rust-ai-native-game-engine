// A PNG image on a shape of a 3D game (`orr_app::Picture3`). Shapes have no texture coordinates, so they come from
// the place on the shape. The pixels of the image are multiplied by their alpha.

// @texture image color = 1, 0, 1, 1
// 0: box, 1: flat ground, 2: sphere or capsule.
// @param shape float = 0
// Half of the size. Of a round shape: the radius, and half the length of the straight part.
// @param half_size vec3 = 1, 1, 1
// The size of one image in the world; 0 fits one image to each side.
// @param tile vec2 = 0, 0
// The width and height of the whole image in pixels, and 1 for sharp pixels.
// @param pixels vec2 = 1, 1
// @param sharp float = 0
// @param tint vec3 = 1, 1, 1
// The shown cell of a sheet: its left and top, then its width and height, as parts of the image.
// @param cell vec4 = 0, 0, 1, 1

const TURN: f32 = 6.2831853;

fn surface(in: SurfaceInput) -> Surface {
    let p = in.local;
    let h = params.half_size;
    // Which side of a box: the same for a whole triangle, also just outside of its edge.
    let side = abs(cross(dpdx(p), dpdy(p)));
    // Once around a round shape: counted from the back, and where that jumps, from the front. The margin keeps
    // neighboring pixels at the same one where both change evenly.
    let turn = atan2(p.x, p.z) / TURN + 0.5;
    let other = fract(turn + 0.5) - 0.5;
    let around = select(turn, other, fwidth(other) + 0.1 < fwidth(turn));

    var at: vec2<f32>;   // on the side, (0, 0) at the top left and (1, 1) at the bottom right
    var size: vec2<f32>; // of the side
    if (params.shape > 1.5) {
        let straight = clamp(p.y, -h.y, h.y);
        let along = straight + h.x * atan2(p.y - straight, length(p.xz));
        size = vec2<f32>(TURN * h.x, 2.0 * h.y + 0.5 * TURN * h.x);
        at = vec2<f32>(around, 0.5 - along / size.y);
    } else if (params.shape > 0.5 || (side.y >= side.x && side.y >= side.z)) {
        size = 2.0 * h.xz;
        at = vec2<f32>(p.x, select(-p.z, p.z, p.y >= 0.0)) / size + 0.5;
    } else if (side.x >= side.z) {
        size = 2.0 * h.zy;
        at = vec2<f32>(select(p.z, -p.z, p.x >= 0.0), -p.y) / size + 0.5;
    } else {
        size = 2.0 * h.xy;
        at = vec2<f32>(select(-p.x, p.x, p.z >= 0.0), -p.y) / size + 0.5;
    }

    var uv = at;
    let tiled = params.tile.x > 0.0;
    if (tiled) {
        var count = size / params.tile;
        if (params.shape > 1.5) {
            count.x = max(round(count.x), 1.0); // whole images around, so that no seam shows
        }
        uv = at * count;
    }
    let step = fwidth(uv);
    let cell = params.cell;
    // How the place on the sheet changes, before anything below makes it jump.
    var dx = dpdx(uv) * cell.zw;
    var dy = dpdy(uv) * cell.zw;
    if (!tiled) {
        // The image repeats: without this its far edge shines through at the edge.
        let edge = min(0.5 * max(step, 1.0 / (params.pixels * cell.zw)), vec2<f32>(0.5));
        let inside = clamp(uv, edge, 1.0 - edge);
        uv = select(inside, vec2<f32>(uv.x, inside.y), params.shape > 1.5);
    }
    let sheet = any(cell.zw < vec2<f32>(1.0));
    if (sheet) {
        uv = cell.xy + fract(uv) * cell.zw;
    }
    if (params.sharp > 0.5) {
        // Squares with an edge of one pixel of the screen. Seen from far away the image is filtered.
        let t = uv * params.pixels;
        let wide = step * cell.zw * params.pixels;
        let border = floor(t + 0.5);
        let square = border + clamp((t - border) / max(wide, vec2<f32>(1e-6)), vec2<f32>(-0.5), vec2<f32>(0.5));
        uv = select(t, square, wide < vec2<f32>(1.0)) / params.pixels;
    }

    var texel = image(uv);
    if (sheet) {
        // The neighbors on the sheet must not show. So the smallest level used is the one where the cell is about a pixel,
        // and the point stays half a pixel of the used level inside the cell.
        let size = params.pixels * cell.zw;
        let most = exp2(floor(log2(max(min(size.x, size.y), 1.0))));
        let texels = max(1.0, max(length(dx * params.pixels), length(dy * params.pixels)));
        let less = min(1.0, most / texels);
        dx *= less;
        dy *= less;
        let inset = min(vec2<f32>(0.5 * exp2(ceil(log2(texels * less)))) / params.pixels, 0.5 * cell.zw);
        uv = clamp(uv, cell.xy + inset, cell.xy + cell.zw - inset);
        texel = textureSampleGrad(surface_texture_0, surface_sampler, uv, dx, dy);
    }
    var s = default_surface(in);
    s.albedo = texel.rgb * params.tint + in.color * (1.0 - texel.a);
    s.emissive = s.albedo * in.emissive;
    return s;
}
