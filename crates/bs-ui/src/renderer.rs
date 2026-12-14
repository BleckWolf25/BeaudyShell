//! @file `renderer.rs`
//!
//! @version 0.2.1
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary `wgpu` + `cosmic-text` GPU cockpit renderer and instanced quad pipelines.
//!
//! @since 13/12/2026
//! @updated 13/12/2026

// ---------- IMPORTS
use std::sync::Arc;

use bs_core::{CommandBlock, CommandStatus};
use bytemuck::{Pod, Zeroable};
use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache};
use wgpu::util::DeviceExt;
use winit::window::Window;

use crate::atlas::{AtlasUploadCtx, GlyphAtlas, to_f32_clamped};
use crate::error::UiError;
use crate::layout::{BlockLayout, CockpitLayout, PromptLayout, RectPx};
use crate::shaders::{RECT_WGSL, TEXT_WGSL};
use crate::state::CockpitState;
use crate::theme::{
    AMBER, BORDER, COBALT, CRIMSON, ColorRgba, ELEVATED, HAIRLINE_PX, INK_MUTED, INK_PRIMARY,
    METADATA_FONT_SIZE, METADATA_LINE_HEIGHT, OUTPUT_FONT_SIZE, OUTPUT_LINE_HEIGHT, PHOSPHOR,
    PRIMARY_FONT_FAMILY, PROMPT_FONT_SIZE, PROMPT_LINE_HEIGHT, SURFACE, VOID, backend_color,
    prompt_strip_color, span_color, status_color,
};

// ---------- CONSTANTS
/// Initial capacity for dynamic quad and glyph instance GPU buffers.
const INITIAL_INSTANCE_CAP: usize = 2048;

/// Unit quad corners indexed by two triangles (`0..6`).
const UNIT_QUAD_CORNERS: [[f32; 2]; 6] = [
    [0.0, 0.0],
    [1.0, 0.0],
    [0.0, 1.0],
    [1.0, 0.0],
    [1.0, 1.0],
    [0.0, 1.0],
];

// ---------- TYPES
/// Viewport uniform payload uploaded each resize/render.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ViewportUniform {
    size: [f32; 2],
    _pad: [f32; 2],
}

/// Unit corner vertex shared by rect and glyph instanced pipelines.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CornerVertex {
    corner: [f32; 2],
}

/// Per-instance solid rectangle descriptor.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct RectInstance {
    rect: [f32; 4],
    color: [f32; 4],
}

/// Per-instance textured glyph descriptor.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlyphInstance {
    rect: [f32; 4],
    uv_rect: [f32; 4],
    color: [f32; 4],
    is_color: f32,
}

/// Context passed while shaping text lines into [`GlyphInstance`] quads.
struct TextDrawContext<'a> {
    font_system: &'a mut FontSystem,
    swash_cache: &'a mut SwashCache,
    atlas: &'a mut GlyphAtlas,
    queue: &'a wgpu::Queue,
    glyphs: &'a mut Vec<GlyphInstance>,
}

/// Origin and fallback color passed to [`emit_buffer_glyphs`].
#[derive(Clone, Copy)]
struct GlyphEmitOrigin {
    x: f32,
    y: f32,
    fallback_color: ColorRgba,
}

/// Input arguments for shaping a single line of text at `(x, y)`.
struct TextSpanRequest<'a> {
    text: &'a str,
    x: f32,
    y: f32,
    max_width: f32,
    font_size: f32,
    line_height: f32,
    color: ColorRgba,
}

/// `wgpu` + `cosmic-text` renderer drawing atomic blocks, hairlines, and prompt cockpit UI.
pub struct WgpuRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    viewport_buf: wgpu::Buffer,
    viewport_bind_group: wgpu::BindGroup,
    corner_buf: wgpu::Buffer,
    rect_pipeline: wgpu::RenderPipeline,
    text_pipeline: wgpu::RenderPipeline,
    rect_instance_buf: wgpu::Buffer,
    rect_instance_cap: usize,
    glyph_instance_buf: wgpu::Buffer,
    glyph_instance_cap: usize,
    atlas: GlyphAtlas,
    font_system: FontSystem,
    swash_cache: SwashCache,
}

// ---------- METHODS
impl WgpuRenderer {
    /// Initializes `wgpu` surface, render pipelines, and `cosmic-text` font shaping state.
    ///
    /// # Errors
    /// Returns [`UiError::Gpu`] if no compatible GPU adapter or device is available.
    pub fn new(window: Arc<Window>) -> Result<Self, UiError> {
        let size = window.inner_size();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance
            .create_surface(window)
            .map_err(|err| UiError::Gpu {
                reason: err.to_string(),
            })?;

        let (adapter, device, queue) = request_gpu(&instance, &surface)?;
        let config = configure_surface(&surface, &adapter, &device, (size.width, size.height))?;

        let (viewport_buf, viewport_bgl, viewport_bind_group) =
            create_viewport_resources(&device, config.width, config.height);
        let atlas_bgl = create_atlas_bind_group_layout(&device);

        let corners: Vec<CornerVertex> = UNIT_QUAD_CORNERS
            .iter()
            .map(|c| CornerVertex { corner: *c })
            .collect();
        let corner_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("bs-corner-vbo"),
            contents: bytemuck::cast_slice(&corners),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let rect_pipeline = create_rect_pipeline(&device, &viewport_bgl, config.format);
        let text_pipeline = create_text_pipeline(&device, &viewport_bgl, &atlas_bgl, config.format);

        let rect_instance_buf = create_instance_buffer::<RectInstance>(
            &device,
            "bs-rect-instances",
            INITIAL_INSTANCE_CAP,
        );
        let glyph_instance_buf = create_instance_buffer::<GlyphInstance>(
            &device,
            "bs-glyph-instances",
            INITIAL_INSTANCE_CAP,
        );
        let atlas = GlyphAtlas::new(&device, &atlas_bgl);

        Ok(Self {
            surface,
            device,
            queue,
            config,
            viewport_buf,
            viewport_bind_group,
            corner_buf,
            rect_pipeline,
            text_pipeline,
            rect_instance_buf,
            rect_instance_cap: INITIAL_INSTANCE_CAP,
            glyph_instance_buf,
            glyph_instance_cap: INITIAL_INSTANCE_CAP,
            atlas,
            font_system: FontSystem::new(),
            swash_cache: SwashCache::new(),
        })
    }

    /// Reconfigures the `wgpu` surface and viewport uniform on window resize.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);

        let uniform = ViewportUniform {
            size: [to_f32_clamped(width), to_f32_clamped(height)],
            _pad: [0.0, 0.0],
        };
        self.queue
            .write_buffer(&self.viewport_buf, 0, bytemuck::bytes_of(&uniform));
    }

    /// Renders one complete frame of blocks, telemetry dock, prompt, and inline overlays.
    ///
    /// # Errors
    /// Returns [`UiError::Gpu`] if acquiring or presenting the swapchain texture fails.
    pub fn render(&mut self, state: &CockpitState, layout: &CockpitLayout) -> Result<(), UiError> {
        let mut rects = Vec::with_capacity(256);
        let mut glyphs = Vec::with_capacity(1024);

        let mut text_ctx = TextDrawContext {
            font_system: &mut self.font_system,
            swash_cache: &mut self.swash_cache,
            atlas: &mut self.atlas,
            queue: &self.queue,
            glyphs: &mut glyphs,
        };

        for block_layout in &layout.blocks {
            if let Some(block) = state.blocks().get(block_layout.block_index) {
                draw_block_card(block, block_layout, &mut rects, &mut text_ctx);
            }
        }

        if let Some(dock_rect) = layout.telemetry_dock_rect {
            push_bordered_rect(&mut rects, dock_rect, ELEVATED, BORDER);
            draw_text_line(
                &mut text_ctx,
                &TextSpanRequest {
                    text: "TELEMETRY DOCK",
                    x: dock_rect.x + 12.0,
                    y: dock_rect.y + 8.0,
                    max_width: dock_rect.width - 24.0,
                    font_size: METADATA_FONT_SIZE,
                    line_height: METADATA_LINE_HEIGHT,
                    color: INK_MUTED,
                },
            );
            for pinned in &layout.pinned_blocks {
                if let Some(block) = state.blocks().get(pinned.block_index) {
                    draw_block_card(block, pinned, &mut rects, &mut text_ctx);
                }
            }
        }

        draw_prompt_dock(state, layout, &mut rects, &mut text_ctx);

        self.upload_instances(&rects, &glyphs);
        self.submit_render_pass(rects.len(), glyphs.len())
    }

    /// Grows dynamic GPU instance buffers when needed and uploads frame batches.
    fn upload_instances(&mut self, rects: &[RectInstance], glyphs: &[GlyphInstance]) {
        if rects.len() > self.rect_instance_cap {
            self.rect_instance_cap = rects.len().next_power_of_two();
            self.rect_instance_buf = create_instance_buffer::<RectInstance>(
                &self.device,
                "bs-rect-instances",
                self.rect_instance_cap,
            );
        }
        if glyphs.len() > self.glyph_instance_cap {
            self.glyph_instance_cap = glyphs.len().next_power_of_two();
            self.glyph_instance_buf = create_instance_buffer::<GlyphInstance>(
                &self.device,
                "bs-glyph-instances",
                self.glyph_instance_cap,
            );
        }

        if !rects.is_empty() {
            self.queue
                .write_buffer(&self.rect_instance_buf, 0, bytemuck::cast_slice(rects));
        }
        if !glyphs.is_empty() {
            self.queue
                .write_buffer(&self.glyph_instance_buf, 0, bytemuck::cast_slice(glyphs));
        }
    }

    /// Records and submits the `wgpu` render pass for rects and glyphs.
    fn submit_render_pass(&self, rect_count: usize, glyph_count: usize) -> Result<(), UiError> {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex) => tex,
            wgpu::CurrentSurfaceTexture::Suboptimal(tex) => {
                drop(tex);
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(UiError::Gpu {
                    reason: String::from("surface validation error"),
                });
            }
        };

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("bs-render-encoder"),
            });

        let bg = VOID.to_linear_f32();
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("bs-cockpit-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: f64::from(bg[0]),
                            g: f64::from(bg[1]),
                            b: f64::from(bg[2]),
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if rect_count > 0 {
                let count = u32::try_from(rect_count).unwrap_or(u32::MAX);
                pass.set_pipeline(&self.rect_pipeline);
                pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                pass.set_vertex_buffer(0, self.corner_buf.slice(..));
                pass.set_vertex_buffer(1, self.rect_instance_buf.slice(..));
                pass.draw(0..6, 0..count);
            }

            if glyph_count > 0 {
                let count = u32::try_from(glyph_count).unwrap_or(u32::MAX);
                pass.set_pipeline(&self.text_pipeline);
                pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                pass.set_bind_group(1, self.atlas.bind_group(), &[]);
                pass.set_vertex_buffer(0, self.corner_buf.slice(..));
                pass.set_vertex_buffer(1, self.glyph_instance_buf.slice(..));
                pass.draw(0..6, 0..count);
            }
        }

        self.queue.submit(Some(encoder.finish()));
        self.queue.present(frame);
        Ok(())
    }
}

// ---------- FUNCTIONS
/// Renders an atomic command block card with hairline borders and metadata header.
fn draw_block_card(
    block: &CommandBlock,
    layout: &BlockLayout,
    rects: &mut Vec<RectInstance>,
    text_ctx: &mut TextDrawContext<'_>,
) {
    let border_col = if layout.focused { COBALT } else { BORDER };
    let fill_col = if layout.focused { ELEVATED } else { SURFACE };
    push_bordered_rect(rects, layout.card_rect, fill_col, border_col);

    let exit_str = match block.status {
        CommandStatus::Running => String::from("running"),
        CommandStatus::Succeeded => format!("{}ms · exit 0", block.duration_ms),
        CommandStatus::Failed { exit_code } => {
            format!("{}ms · exit {exit_code}", block.duration_ms)
        }
        _ => String::from("unknown"),
    };
    let branch_part = block
        .git_branch
        .as_deref()
        .map_or_else(String::new, |b| format!(" ({b})"));
    let header_left = format!(
        "[{}] {}{}",
        block.backend.badge_label(),
        block.cwd,
        branch_part
    );

    draw_text_line(
        text_ctx,
        &TextSpanRequest {
            text: &header_left,
            x: layout.header_rect.x,
            y: layout.header_rect.y,
            max_width: layout.header_rect.width * 0.72,
            font_size: METADATA_FONT_SIZE,
            line_height: METADATA_LINE_HEIGHT,
            color: backend_color(&block.backend),
        },
    );
    draw_text_line(
        text_ctx,
        &TextSpanRequest {
            text: &exit_str,
            x: layout.header_rect.x + (layout.header_rect.width - 160.0).max(0.0),
            y: layout.header_rect.y,
            max_width: 160.0,
            font_size: METADATA_FONT_SIZE,
            line_height: METADATA_LINE_HEIGHT,
            color: status_color(block.status),
        },
    );

    let cmd_line = format!("$ {}", block.command_text);
    draw_text_line(
        text_ctx,
        &TextSpanRequest {
            text: &cmd_line,
            x: layout.body_rect.x,
            y: layout.body_rect.y,
            max_width: layout.body_rect.width,
            font_size: OUTPUT_FONT_SIZE,
            line_height: OUTPUT_LINE_HEIGHT,
            color: INK_PRIMARY,
        },
    );

    let mut line_y = layout.body_rect.y + OUTPUT_LINE_HEIGHT;
    for line in block.output.lines().take(18) {
        if line_y + OUTPUT_LINE_HEIGHT > layout.card_rect.y + layout.card_rect.height {
            break;
        }
        draw_text_line(
            text_ctx,
            &TextSpanRequest {
                text: line,
                x: layout.body_rect.x,
                y: line_y,
                max_width: layout.body_rect.width,
                font_size: OUTPUT_FONT_SIZE,
                line_height: OUTPUT_LINE_HEIGHT,
                color: INK_PRIMARY,
            },
        );
        line_y += OUTPUT_LINE_HEIGHT;
    }
}

/// Renders the bottom-docked prompt bar, `2px` accent strip, caret, and syntax tokens.
fn draw_prompt_dock(
    state: &CockpitState,
    layout: &CockpitLayout,
    rects: &mut Vec<RectInstance>,
    text_ctx: &mut TextDrawContext<'_>,
) {
    let p_layout = &layout.prompt;
    push_bordered_rect(rects, p_layout.dock_rect, SURFACE, BORDER);

    let strip_color = prompt_strip_color(state.active_backend(), state.analysis().risk.level);
    push_solid_rect(rects, p_layout.accent_strip_rect, strip_color);

    let branch = state
        .git_branch()
        .map_or_else(String::new, |b| format!(" · {b}"));
    let meta = format!(
        "{} · {}{}",
        state.active_backend().badge_label(),
        state.cwd_display(),
        branch
    );
    draw_text_line(
        text_ctx,
        &TextSpanRequest {
            text: &meta,
            x: p_layout.input_rect.x,
            y: p_layout.dock_rect.y + 10.0,
            max_width: p_layout.input_rect.width,
            font_size: METADATA_FONT_SIZE,
            line_height: METADATA_LINE_HEIGHT,
            color: INK_MUTED,
        },
    );

    if let Some(notice) = state.status_notice() {
        draw_text_line(
            text_ctx,
            &TextSpanRequest {
                text: notice,
                x: p_layout.input_rect.x + (p_layout.input_rect.width - 260.0).max(0.0),
                y: p_layout.dock_rect.y + 10.0,
                max_width: 260.0,
                font_size: METADATA_FONT_SIZE,
                line_height: METADATA_LINE_HEIGHT,
                color: PHOSPHOR,
            },
        );
    }

    let caret_x = compute_caret_x(state, p_layout.input_rect);
    let caret_rect = RectPx::new(
        caret_x,
        p_layout.input_rect.y + 2.0,
        2.0,
        PROMPT_LINE_HEIGHT - 4.0,
    );
    push_solid_rect(rects, caret_rect, strip_color);
    draw_highlighted_prompt(state, p_layout.input_rect, text_ctx);
    draw_prompt_overlays(state, p_layout, rects, text_ctx);
}

/// Renders danger underlines, `Ctrl+R` search rows, routing pills, and the Argument Lens.
fn draw_prompt_overlays(
    state: &CockpitState,
    p_layout: &PromptLayout,
    rects: &mut Vec<RectInstance>,
    text_ctx: &mut TextDrawContext<'_>,
) {
    for underline in &p_layout.danger_underlines {
        push_solid_rect(rects, *underline, CRIMSON);
    }

    if state.history_search_open() {
        let mut sy = p_layout.input_rect.y + PROMPT_LINE_HEIGHT + 8.0;
        for entry in state.search_results().iter().take(5) {
            let line = format!("[{}] {}", entry.backend, entry.command_text);
            draw_text_line(
                text_ctx,
                &TextSpanRequest {
                    text: &line,
                    x: p_layout.input_rect.x,
                    y: sy,
                    max_width: p_layout.input_rect.width,
                    font_size: OUTPUT_FONT_SIZE,
                    line_height: OUTPUT_LINE_HEIGHT,
                    color: COBALT,
                },
            );
            sy += OUTPUT_LINE_HEIGHT;
        }
    }

    if let (Some(pill_rect), Some(pill)) = (
        p_layout.routing_pill_rect,
        state.analysis().routing.as_ref(),
    ) {
        push_bordered_rect(rects, pill_rect, ELEVATED, AMBER);
        draw_text_line(
            text_ctx,
            &TextSpanRequest {
                text: &pill.label,
                x: pill_rect.x + 8.0,
                y: pill_rect.y + 2.0,
                max_width: pill_rect.width - 16.0,
                font_size: METADATA_FONT_SIZE,
                line_height: METADATA_LINE_HEIGHT,
                color: AMBER,
            },
        );
    }

    if let (Some(lens_rect), Some(lens)) = (p_layout.lens_rect, state.argument_lens()) {
        push_bordered_rect(rects, lens_rect, ELEVATED, BORDER);
        let mut y = lens_rect.y + 8.0;
        for entry in &lens.entries {
            let line = format!("{}  {}", entry.flag, entry.summary);
            draw_text_line(
                text_ctx,
                &TextSpanRequest {
                    text: &line,
                    x: lens_rect.x + 10.0,
                    y,
                    max_width: lens_rect.width - 20.0,
                    font_size: OUTPUT_FONT_SIZE,
                    line_height: OUTPUT_LINE_HEIGHT,
                    color: PHOSPHOR,
                },
            );
            y += OUTPUT_LINE_HEIGHT;
        }
    }
}

/// Renders the prompt line using `Tree-sitter` token colors plus muted ghost completion.
fn draw_highlighted_prompt(
    state: &CockpitState,
    input_rect: RectPx,
    text_ctx: &mut TextDrawContext<'_>,
) {
    let prompt = state.prompt_text();
    let mut rich: Vec<(&str, Attrs<'_>)> = Vec::new();
    let base_attrs = Attrs::new().family(Family::Name(PRIMARY_FONT_FAMILY));
    rich.push(("$ ", base_attrs.clone().color(PHOSPHOR.to_cosmic())));

    let mut pos = 0_usize;
    for span in &state.analysis().spans {
        if span.range.start > pos
            && let Some(gap) = prompt.get(pos..span.range.start)
        {
            rich.push((gap, base_attrs.clone().color(INK_PRIMARY.to_cosmic())));
        }
        if let Some(tok) = prompt.get(span.range.clone()) {
            let color = span_color(span.kind, span.warning).to_cosmic();
            rich.push((tok, base_attrs.clone().color(color)));
            pos = span.range.end;
        }
    }
    if pos < prompt.len()
        && let Some(tail) = prompt.get(pos..)
    {
        rich.push((tail, base_attrs.clone().color(INK_PRIMARY.to_cosmic())));
    }
    if let Some(ghost) = state.ghost_text() {
        rich.push((ghost, base_attrs.clone().color(INK_MUTED.to_cosmic())));
    }

    let mut buffer = Buffer::new(
        text_ctx.font_system,
        Metrics::new(PROMPT_FONT_SIZE, PROMPT_LINE_HEIGHT),
    );
    buffer.set_size(Some(input_rect.width), Some(PROMPT_LINE_HEIGHT * 2.0));
    buffer.set_rich_text(rich, &base_attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(text_ctx.font_system, false);
    emit_buffer_glyphs(
        &buffer,
        GlyphEmitOrigin {
            x: input_rect.x,
            y: input_rect.y,
            fallback_color: INK_PRIMARY,
        },
        text_ctx,
    );
}

/// Computes the horizontal pixel position of the prompt cursor caret.
fn compute_caret_x(state: &CockpitState, input_rect: RectPx) -> f32 {
    let clamped = state.cursor_byte().min(state.prompt_text().len());
    let chars_before = state
        .prompt_text()
        .get(..clamped)
        .map_or(0, |s| s.chars().count());
    let col_f = u16::try_from(chars_before + 2).map_or(2.0, f32::from);
    input_rect.x + col_f * 8.4
}

/// Shapes a plain text line and appends glyph instances.
fn draw_text_line(ctx: &mut TextDrawContext<'_>, req: &TextSpanRequest<'_>) {
    if req.text.is_empty() || req.max_width <= 4.0 {
        return;
    }
    let attrs = Attrs::new()
        .family(Family::Name(PRIMARY_FONT_FAMILY))
        .color(req.color.to_cosmic());
    let mut buffer = Buffer::new(
        ctx.font_system,
        Metrics::new(req.font_size, req.line_height),
    );
    buffer.set_size(Some(req.max_width), Some(req.line_height * 2.0));
    buffer.set_text(req.text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(ctx.font_system, false);
    emit_buffer_glyphs(
        &buffer,
        GlyphEmitOrigin {
            x: req.x,
            y: req.y,
            fallback_color: req.color,
        },
        ctx,
    );
}

/// Converts shaped `cosmic-text` runs into textured GPU [`GlyphInstance`] quads.
fn emit_buffer_glyphs(buffer: &Buffer, origin: GlyphEmitOrigin, ctx: &mut TextDrawContext<'_>) {
    for run in buffer.layout_runs() {
        for glyph in run.glyphs {
            let physical = glyph.physical((origin.x, origin.y + run.line_y), 1.0);
            let mut upload = AtlasUploadCtx {
                font_system: ctx.font_system,
                swash_cache: ctx.swash_cache,
                queue: ctx.queue,
            };
            let Some(cached) = ctx.atlas.get_or_upload(&mut upload, physical.cache_key) else {
                continue;
            };
            let gx = i16::try_from(physical.x + cached.left).map_or(0.0, f32::from);
            let gy = i16::try_from(physical.y - cached.top).map_or(0.0, f32::from);
            let gw = to_f32_clamped(cached.width);
            let gh = to_f32_clamped(cached.height);
            let color = glyph
                .color_opt
                .map_or(origin.fallback_color, |c| ColorRgba {
                    r: c.r(),
                    g: c.g(),
                    b: c.b(),
                    a: c.a(),
                });

            ctx.glyphs.push(GlyphInstance {
                rect: [gx, gy, gw, gh],
                uv_rect: cached.uv_rect,
                color: color.to_linear_f32(),
                is_color: if cached.is_color { 1.0 } else { 0.0 },
            });
        }
    }
}

/// Pushes a filled rectangle and its `1px` crisp border edges.
fn push_bordered_rect(
    rects: &mut Vec<RectInstance>,
    rect: RectPx,
    fill: ColorRgba,
    border: ColorRgba,
) {
    push_solid_rect(rects, rect, fill);
    push_solid_rect(
        rects,
        RectPx::new(rect.x, rect.y, rect.width, HAIRLINE_PX),
        border,
    );
    push_solid_rect(
        rects,
        RectPx::new(
            rect.x,
            rect.y + rect.height - HAIRLINE_PX,
            rect.width,
            HAIRLINE_PX,
        ),
        border,
    );
    push_solid_rect(
        rects,
        RectPx::new(rect.x, rect.y, HAIRLINE_PX, rect.height),
        border,
    );
    push_solid_rect(
        rects,
        RectPx::new(
            rect.x + rect.width - HAIRLINE_PX,
            rect.y,
            HAIRLINE_PX,
            rect.height,
        ),
        border,
    );
}

/// Pushes a single solid rectangle instance.
fn push_solid_rect(rects: &mut Vec<RectInstance>, rect: RectPx, color: ColorRgba) {
    rects.push(RectInstance {
        rect: [rect.x, rect.y, rect.width, rect.height],
        color: color.to_linear_f32(),
    });
}

/// Requests the GPU adapter and logical device for a surface.
///
/// # Errors
/// Returns [`UiError::Gpu`] if no compatible adapter or device is available.
fn request_gpu(
    instance: &wgpu::Instance,
    surface: &wgpu::Surface<'_>,
) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue), UiError> {
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: Some(surface),
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .map_err(|err| UiError::Gpu {
        reason: err.to_string(),
    })?;

    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("bs-wgpu-device"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        default_queue: wgpu::QueueDescriptor { label: None },
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
    .map_err(|err| UiError::Gpu {
        reason: err.to_string(),
    })?;

    Ok((adapter, device, queue))
}

/// Picks the best supported `sRGB` format and configures the surface.
///
/// # Errors
/// Returns [`UiError::Gpu`] if the surface reports zero texture formats.
fn configure_surface(
    surface: &wgpu::Surface<'_>,
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    size: (u32, u32),
) -> Result<wgpu::SurfaceConfiguration, UiError> {
    let (width, height) = size;
    let caps = surface.get_capabilities(adapter);
    let format = caps
        .formats
        .iter()
        .copied()
        .find(|f| {
            matches!(
                f,
                wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Rgba8UnormSrgb
            )
        })
        .or_else(|| caps.formats.first().copied())
        .ok_or_else(|| UiError::Gpu {
            reason: String::from("surface reported zero texture formats"),
        })?;

    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: width.max(1),
        height: height.max(1),
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: caps
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Opaque),
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
        color_space: wgpu::SurfaceColorSpace::Auto,
    };
    surface.configure(device, &config);
    Ok(config)
}

/// Creates the viewport uniform buffer with its bind group layout and bind group.
fn create_viewport_resources(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Buffer, wgpu::BindGroupLayout, wgpu::BindGroup) {
    let viewport_uniform = ViewportUniform {
        size: [to_f32_clamped(width), to_f32_clamped(height)],
        _pad: [0.0, 0.0],
    };
    let viewport_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("bs-viewport-uniform"),
        contents: bytemuck::bytes_of(&viewport_uniform),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });

    let viewport_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("bs-viewport-bgl"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let viewport_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("bs-viewport-bg"),
        layout: &viewport_bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: viewport_buf.as_entire_binding(),
        }],
    });
    (viewport_buf, viewport_bgl, viewport_bind_group)
}

/// Creates the atlas texture + sampler bind group layout.
fn create_atlas_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("bs-atlas-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

/// Allocates a dynamic vertex-step instance buffer.
fn create_instance_buffer<T>(device: &wgpu::Device, label: &str, capacity: usize) -> wgpu::Buffer {
    let byte_size = u64::try_from(capacity * std::mem::size_of::<T>()).unwrap_or(65_536);
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: byte_size,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Creates the solid-rectangle instanced `RenderPipeline`.
fn create_rect_pipeline(
    device: &wgpu::Device,
    viewport_bgl: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("bs-rect-shader"),
        source: wgpu::ShaderSource::Wgsl(RECT_WGSL.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("bs-rect-pipeline-layout"),
        bind_group_layouts: &[Some(viewport_bgl)],
        immediate_size: 0,
    });

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("bs-rect-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[
                Some(wgpu::VertexBufferLayout {
                    array_stride: u64::try_from(std::mem::size_of::<CornerVertex>()).unwrap_or(0),
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2],
                }),
                Some(wgpu::VertexBufferLayout {
                    array_stride: u64::try_from(std::mem::size_of::<RectInstance>()).unwrap_or(0),
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![1 => Float32x4, 2 => Float32x4],
                }),
            ],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// Creates the textured-glyph instanced `RenderPipeline`.
fn create_text_pipeline(
    device: &wgpu::Device,
    viewport_bgl: &wgpu::BindGroupLayout,
    atlas_bgl: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("bs-text-shader"),
        source: wgpu::ShaderSource::Wgsl(TEXT_WGSL.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("bs-text-pipeline-layout"),
        bind_group_layouts: &[Some(viewport_bgl), Some(atlas_bgl)],
        immediate_size: 0,
    });

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("bs-text-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[
                Some(wgpu::VertexBufferLayout {
                    array_stride: u64::try_from(std::mem::size_of::<CornerVertex>()).unwrap_or(0),
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2],
                }),
                Some(wgpu::VertexBufferLayout {
                    array_stride: u64::try_from(std::mem::size_of::<GlyphInstance>()).unwrap_or(0),
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![
                        1 => Float32x4,
                        2 => Float32x4,
                        3 => Float32x4,
                        4 => Float32
                    ],
                }),
            ],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}
