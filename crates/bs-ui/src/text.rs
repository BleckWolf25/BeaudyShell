//! @file `text.rs`
//!
//! @version 0.1.3
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary `cosmic-text` monospace glyph shaping, sub-pixel width measurement, and `ANSI` spans.
//!
//! @since 14/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use bs_core::OutputStyleSpan;
use bytemuck::{Pod, Zeroable};
use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};

use crate::atlas::{AtlasUploadCtx, GlyphAtlas, to_f32_clamped};
use crate::theme::{ColorRgba, INK_PRIMARY, ansi_color_to_rgba};

// ---------- CONSTANTS
/// Preferred monospace font families probed in order against the host font database.
const PREFERRED_MONO_FONTS: &[&str] = &[
    "JetBrains Mono",
    "Cascadia Mono",
    "Cascadia Code",
    "Consolas",
    "DejaVu Sans Mono",
    "Liberation Mono",
    "Ubuntu Mono",
    "Menlo",
    "SF Mono",
    "Courier New",
];

// ---------- TYPES
/// Per-instance textured glyph descriptor uploaded to the `wgpu` vertex buffer.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct GlyphInstance {
    /// Physical pixel `[x, y, width, height]` quad bounds.
    pub rect: [f32; 4],
    /// Normalized `[u0, v0, u1, v1]` atlas texture coordinates.
    pub uv_rect: [f32; 4],
    /// Linear `RGBA` foreground tint.
    pub color: [f32; 4],
    /// `1.0` for full-color `RGBA` emoji glyphs, `0.0` for tinted alpha masks.
    pub is_color: f32,
}

/// Destination slice and `GPU` transfer queue passed to [`TextEngine`] draw methods.
pub struct TextSink<'a> {
    /// Output glyph instance buffer.
    pub glyphs: &'a mut Vec<GlyphInstance>,
    /// `wgpu` queue used for on-demand atlas uploads.
    pub queue: &'a wgpu::Queue,
    /// Active `HiDPI` scale factor.
    pub scale: f32,
}

/// Origin coordinates and default foreground tint for glyph emission.
#[derive(Clone, Copy)]
struct EmitOrigin {
    x: f32,
    y: f32,
    fallback_color: ColorRgba,
}

/// Request to shape and draw a single line of text at logical `(x, y)`.
pub struct TextSpanRequest<'a> {
    /// Text to render.
    pub text: &'a str,
    /// Logical X origin.
    pub x: f32,
    /// Logical Y origin.
    pub y: f32,
    /// Logical maximum width before clipping/wrapping.
    pub max_width: f32,
    /// Logical font size in pixels.
    pub font_size: f32,
    /// Logical line height in pixels.
    pub line_height: f32,
    /// Foreground color.
    pub color: ColorRgba,
}

/// Request to shape and draw pre-styled rich spans (syntax highlighting or `ANSI` colors).
pub struct RichLineRequest<'a> {
    /// Ordered `(text, color, bold)` spans forming one line or wrapped block.
    pub spans: Vec<(&'a str, ColorRgba, bool)>,
    /// Logical X origin.
    pub x: f32,
    /// Logical Y origin.
    pub y: f32,
    /// Logical maximum width.
    pub max_width: f32,
    /// Logical maximum height.
    pub max_height: f32,
    /// Logical font size in pixels.
    pub font_size: f32,
    /// Logical line height in pixels.
    pub line_height: f32,
}

/// Shaped `cosmic-text` engine paired with the `GPU` [`GlyphAtlas`].
pub struct TextEngine {
    font_system: FontSystem,
    swash_cache: SwashCache,
    atlas: GlyphAtlas,
}

// ---------- METHODS
impl TextEngine {
    /// Initializes font database, binds an installed monospace face, and allocates the atlas.
    #[must_use]
    pub fn new(device: &wgpu::Device, atlas_bgl: &wgpu::BindGroupLayout) -> Self {
        let mut font_system = FontSystem::new();
        if let Some(mono_family) = resolve_monospace_family(&font_system) {
            tracing::info!(font = %mono_family, "selected monospace font family");
            font_system.db_mut().set_monospace_family(mono_family);
        }
        Self {
            font_system,
            swash_cache: SwashCache::new(),
            atlas: GlyphAtlas::new(device, atlas_bgl),
        }
    }

    /// Returns the atlas bind group for the text render pipeline.
    #[must_use]
    pub const fn atlas_bind_group(&self) -> &wgpu::BindGroup {
        self.atlas.bind_group()
    }

    /// Measures exact logical advance width of `text` for pixel-accurate caret placement.
    pub fn measure_width(&mut self, text: &str, font_size: f32, line_height: f32) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let attrs = Attrs::new().family(Family::Monospace);
        let mut buffer = Buffer::new(&mut self.font_system, Metrics::new(font_size, line_height));
        buffer.set_size(Some(8192.0), Some(line_height * 2.0));
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.font_system, false);
        buffer.layout_runs().next().map_or(0.0, |run| run.line_w)
    }

    /// Shapes a single plain-colored text line at `sink.scale` into `sink.glyphs`.
    pub fn draw_line(&mut self, sink: &mut TextSink<'_>, req: &TextSpanRequest<'_>) {
        if req.text.is_empty() || req.max_width <= 4.0 {
            return;
        }
        let scale = sink.scale;
        let attrs = Attrs::new()
            .family(Family::Monospace)
            .color(req.color.to_cosmic());
        let mut buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(req.font_size * scale, req.line_height * scale),
        );
        buffer.set_size(
            Some(req.max_width * scale),
            Some(req.line_height * 2.0 * scale),
        );
        buffer.set_text(req.text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.font_system, false);
        self.emit_buffer(
            &buffer,
            EmitOrigin {
                x: req.x * scale,
                y: req.y * scale,
                fallback_color: req.color,
            },
            sink,
        );
    }

    /// Shapes rich multi-color text (wrapping within `max_width` and `max_height`).
    pub fn draw_rich(&mut self, sink: &mut TextSink<'_>, req: &RichLineRequest<'_>) {
        if req.spans.is_empty() || req.max_width <= 4.0 {
            return;
        }
        let scale = sink.scale;
        let base_attrs = Attrs::new().family(Family::Monospace);
        let rich: Vec<(&str, Attrs<'_>)> = req
            .spans
            .iter()
            .filter(|(s, _, _)| !s.is_empty())
            .map(|(text, color, bold)| {
                let mut attrs = base_attrs.clone().color(color.to_cosmic());
                if *bold {
                    attrs = attrs.weight(Weight::BOLD);
                }
                (*text, attrs)
            })
            .collect();

        if rich.is_empty() {
            return;
        }

        let mut buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(req.font_size * scale, req.line_height * scale),
        );
        buffer.set_size(Some(req.max_width * scale), Some(req.max_height * scale));
        buffer.set_rich_text(rich, &base_attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.font_system, false);
        self.emit_buffer(
            &buffer,
            EmitOrigin {
                x: req.x * scale,
                y: req.y * scale,
                fallback_color: INK_PRIMARY,
            },
            sink,
        );
    }

    /// Converts shaped `cosmic-text` runs into [`GlyphInstance`] quads.
    fn emit_buffer(&mut self, buffer: &Buffer, origin: EmitOrigin, sink: &mut TextSink<'_>) {
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                let physical = glyph.physical((origin.x, origin.y + run.line_y), 1.0);
                let mut upload = AtlasUploadCtx {
                    font_system: &mut self.font_system,
                    swash_cache: &mut self.swash_cache,
                    queue: sink.queue,
                };
                let Some(cached) = self.atlas.get_or_upload(&mut upload, physical.cache_key) else {
                    continue;
                };
                let gx = i16::try_from(physical.x + cached.left).map_or(0.0, f32::from);
                let gy = i16::try_from(physical.y - cached.top).map_or(0.0, f32::from);
                let color = glyph
                    .color_opt
                    .map_or(origin.fallback_color, |c| ColorRgba {
                        r: c.r(),
                        g: c.g(),
                        b: c.b(),
                        a: c.a(),
                    });

                sink.glyphs.push(GlyphInstance {
                    rect: [
                        gx,
                        gy,
                        to_f32_clamped(cached.width),
                        to_f32_clamped(cached.height),
                    ],
                    uv_rect: cached.uv_rect,
                    color: color.to_linear_f32(),
                    is_color: if cached.is_color { 1.0 } else { 0.0 },
                });
            }
        }
    }
}

// ---------- FUNCTIONS
/// Resolves the best installed monospace font family from the system font database.
fn resolve_monospace_family(font_system: &FontSystem) -> Option<String> {
    let db = font_system.db();
    for candidate in PREFERRED_MONO_FONTS {
        let found = db.faces().any(|face| {
            face.families
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(candidate))
        });
        if found {
            return Some((*candidate).to_string());
        }
    }
    db.faces()
        .find(|face| face.monospaced)
        .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
}

/// Splits `output` into `(slice, ColorRgba, bold)` spans using `style_spans`.
#[must_use]
pub fn slice_styled_output<'a>(
    output: &'a str,
    style_spans: &[OutputStyleSpan],
) -> Vec<(&'a str, ColorRgba, bool)> {
    let mut out = Vec::new();
    let mut pos = 0_usize;

    for span in style_spans {
        let start = span.range.start.clamp(pos, output.len());
        let end = span.range.end.clamp(start, output.len());
        if start > pos
            && let Some(gap) = output.get(pos..start)
        {
            out.push((gap, INK_PRIMARY, false));
        }
        if let Some(chunk) = output.get(start..end)
            && !chunk.is_empty()
        {
            let color = span.style.fg.map_or(INK_PRIMARY, ansi_color_to_rgba);
            out.push((chunk, color, span.style.bold));
        }
        pos = end;
    }

    if pos < output.len()
        && let Some(tail) = output.get(pos..)
    {
        out.push((tail, INK_PRIMARY, false));
    }
    out
}
