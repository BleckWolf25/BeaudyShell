//! @file `shaders.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary `WGSL` shaders for instanced UI panels, hairlines, and glyph atlas quads.
//!
//! @since 13/12/2026
//! @updated 14/12/2026
// ---------- CONSTANTS
/// Instanced solid rectangle shader supporting crisp `1px` hairline borders and card surfaces.
pub const RECT_WGSL: &str = r"
struct Viewport {
    size: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0)
var<uniform> u_viewport: Viewport;

struct VertexIn {
    @location(0) corner: vec2<f32>,
    @location(1) rect: vec4<f32>,
    @location(2) color: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    let pixel = v.rect.xy + v.corner * v.rect.zw;
    let ndc_x = (pixel.x / u_viewport.size.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (pixel.y / u_viewport.size.y) * 2.0;

    var out: VertexOut;
    out.clip_pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.color = v.color;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    return in.color;
}
";

/// Instanced textured glyph shader reading from the `Rgba8Unorm` `cosmic-text` atlas.
pub const TEXT_WGSL: &str = r"
struct Viewport {
    size: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0)
var<uniform> u_viewport: Viewport;

@group(1) @binding(0)
var t_atlas: texture_2d<f32>;

@group(1) @binding(1)
var s_atlas: sampler;

struct GlyphIn {
    @location(0) corner: vec2<f32>,
    @location(1) rect: vec4<f32>,
    @location(2) uv_rect: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) is_color: f32,
};

struct GlyphOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) is_color: f32,
};

@vertex
fn vs_main(v: GlyphIn) -> GlyphOut {
    let pixel = v.rect.xy + v.corner * v.rect.zw;
    let ndc_x = (pixel.x / u_viewport.size.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (pixel.y / u_viewport.size.y) * 2.0;

    var out: GlyphOut;
    out.clip_pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.uv = mix(v.uv_rect.xy, v.uv_rect.zw, v.corner);
    out.color = v.color;
    out.is_color = v.is_color;
    return out;
}

@fragment
fn fs_main(in: GlyphOut) -> @location(0) vec4<f32> {
    let sample = textureSample(t_atlas, s_atlas, in.uv);
    if (in.is_color > 0.5) {
        return sample;
    }
    return vec4<f32>(in.color.rgb, in.color.a * sample.a);
}
";
