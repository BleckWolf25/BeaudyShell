//! @file `draw.rs`
//!
//! @version 0.2.3
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Scissored Tactile Hardware Console scene builder with custom chrome and text selection.
//!
//! @since 14/12/2026
//! @updated 18/12/2026

// ---------- IMPORTS
use bs_core::{CommandBlock, CommandStatus};

use super::gpu::{DrawBatch, RectInstance, SceneFrame};
use crate::layout::{
    BlockLayout, CockpitLayout, PromptLayout, RectPx, STATUS_MIN_BAR_PX, TAB_CLOSE_ZONE_PX,
    TAB_OVERFLOW_PX, TabStripLayout, TopBarLayout, tab_close_rect,
};
use crate::state::{CockpitState, SHORTCUTS};
use crate::text::{
    GlyphInstance, RichLineRequest, TextBoxSpec, TextEngine, TextSink, TextSpanRequest,
    slice_styled_output,
};
use crate::theme::{
    AMBER, BORDER, COBALT, CRIMSON, ColorRgba, ELEVATED, HAIRLINE_PX, HEADER_STRIP, INK_MUTED,
    INK_PRIMARY, PHOSPHOR, SCROLLBAR_THUMB, SCROLLBAR_TRACK, SURFACE, Typography, VOID,
    backend_color, prompt_strip_color, span_color, status_color,
};

// ---------- TYPES
/// Borrowed `GPU` transfer queue, `HiDPI` scale, and cursor hover coordinates.
pub struct SceneParams<'a> {
    /// Active `wgpu` queue.
    pub queue: &'a wgpu::Queue,
    /// Active display scale factor.
    pub scale: f32,
    /// Logical cursor position for subtle hover feedback.
    pub hover_pos: (f32, f32),
}

/// Mutable batch accumulator constructing a scissored [`SceneFrame`].
struct SceneDrawTarget<'a> {
    rects: Vec<RectInstance>,
    glyphs: Vec<GlyphInstance>,
    batches: Vec<DrawBatch>,
    queue: &'a wgpu::Queue,
    scale: f32,
    hover_pos: (f32, f32),
}

// ---------- METHODS
impl<'a> SceneDrawTarget<'a> {
    /// Creates an empty [`SceneDrawTarget`].
    fn new(params: &SceneParams<'a>) -> Self {
        Self {
            rects: Vec::with_capacity(512),
            glyphs: Vec::with_capacity(2048),
            batches: Vec::with_capacity(8),
            queue: params.queue,
            scale: params.scale,
            hover_pos: params.hover_pos,
        }
    }

    /// Runs `f` and records its emitted rects/glyphs as a scissored [`DrawBatch`].
    fn with_batch<F>(&mut self, scissor_logical: Option<RectPx>, f: F)
    where
        F: FnOnce(&mut Self),
    {
        let r_start = u32::try_from(self.rects.len()).unwrap_or(u32::MAX);
        let g_start = u32::try_from(self.glyphs.len()).unwrap_or(u32::MAX);
        f(self);
        let r_end = u32::try_from(self.rects.len()).unwrap_or(u32::MAX);
        let g_end = u32::try_from(self.glyphs.len()).unwrap_or(u32::MAX);
        if r_end > r_start || g_end > g_start {
            self.batches.push(DrawBatch {
                scissor: scissor_logical.map(|r| scale_rect_u32(r, self.scale)),
                rect_range: r_start..r_end,
                glyph_range: g_start..g_end,
            });
        }
    }

    /// Pushes a solid rectangle scaled to physical pixels.
    fn solid_rect(&mut self, rect: RectPx, color: ColorRgba) {
        self.rects.push(RectInstance {
            rect: [
                rect.x * self.scale,
                rect.y * self.scale,
                rect.width * self.scale,
                rect.height * self.scale,
            ],
            color: color.to_linear_f32(),
        });
    }

    /// Pushes a filled rectangle with a crisp `1px` border.
    fn bordered_rect(&mut self, rect: RectPx, fill: ColorRgba, border: ColorRgba) {
        self.solid_rect(rect, fill);
        draw_rect_outline(self, rect, HAIRLINE_PX, border);
    }

    /// Draws a single line of text into the current batch.
    fn line(&mut self, text_engine: &mut TextEngine, req: &TextSpanRequest<'_>) {
        let mut sink = TextSink {
            glyphs: &mut self.glyphs,
            queue: self.queue,
            scale: self.scale,
        };
        text_engine.draw_line(&mut sink, req);
    }

    /// Draws multi-color wrapped text into the current batch.
    fn rich(&mut self, text_engine: &mut TextEngine, req: &RichLineRequest<'_>) {
        let mut sink = TextSink {
            glyphs: &mut self.glyphs,
            queue: self.queue,
            scale: self.scale,
        };
        text_engine.draw_rich(&mut sink, req);
    }

    /// Consumes the builder into a [`SceneFrame`].
    fn finish(self) -> SceneFrame {
        SceneFrame {
            rects: self.rects,
            glyphs: self.glyphs,
            batches: self.batches,
        }
    }
}

// ---------- FUNCTIONS
/// Builds the complete scissored [`SceneFrame`] for one cockpit frame.
pub fn build_scene(
    state: &CockpitState,
    layout: &CockpitLayout,
    text: &mut TextEngine,
    params: &SceneParams<'_>,
) -> SceneFrame {
    let mut target = SceneDrawTarget::new(params);

    target.with_batch(Some(layout.top_bar.bar_rect), |t| {
        draw_top_bar(state, layout, text, t);
    });

    target.with_batch(Some(layout.canvas_rect), |t| {
        draw_canvas(state, layout, text, t);
    });

    if let Some(dock_rect) = layout.telemetry_dock_rect {
        target.with_batch(Some(dock_rect), |t| {
            draw_telemetry_dock(state, layout, text, t);
        });
    }

    target.with_batch(Some(layout.prompt.dock_rect), |t| {
        draw_prompt_dock(state, &layout.prompt, text, t);
    });

    target.with_batch(None, |t| {
        draw_overlays(state, &layout.prompt, text, t);
        let (vw, vh) = layout.viewport_size;
        draw_rect_outline(t, RectPx::new(0.0, 0.0, vw, vh), HAIRLINE_PX, BORDER);
    });

    target.finish()
}

/// Draws four `thickness` border edges around `rect` without filling its interior.
fn draw_rect_outline(t: &mut SceneDrawTarget<'_>, rect: RectPx, thickness: f32, border: ColorRgba) {
    t.solid_rect(RectPx::new(rect.x, rect.y, rect.width, thickness), border);
    t.solid_rect(
        RectPx::new(
            rect.x,
            rect.y + rect.height - thickness,
            rect.width,
            thickness,
        ),
        border,
    );
    t.solid_rect(RectPx::new(rect.x, rect.y, thickness, rect.height), border);
    t.solid_rect(
        RectPx::new(
            rect.x + rect.width - thickness,
            rect.y,
            thickness,
            rect.height,
        ),
        border,
    );
}

/// Renders the custom frameless window bar, mini hardware emblem, pills, and window buttons.
fn draw_top_bar(
    state: &CockpitState,
    layout: &CockpitLayout,
    text: &mut TextEngine,
    t: &mut SceneDrawTarget<'_>,
) {
    let bar = layout.top_bar.bar_rect;
    t.solid_rect(bar, HEADER_STRIP);
    t.solid_rect(
        RectPx::new(
            bar.x,
            bar.y + bar.height - HAIRLINE_PX,
            bar.width,
            HAIRLINE_PX,
        ),
        BORDER,
    );

    draw_mini_emblem(t, layout.top_bar.logo_rect);
    // The wordmark yields its space to the tab strip as soon as a second tab opens.
    if layout.top_bar.tab_strip.tabs.is_empty() {
        t.line(
            text,
            &TextSpanRequest {
                text: "BEAUDYSHELL",
                x: layout.top_bar.logo_rect.x + layout.top_bar.logo_rect.width + 10.0,
                y: bar.y + 11.0,
                max_width: 106.0,
                font_size: state.typography().metadata_font_size,
                line_height: state.typography().metadata_line_height,
                color: INK_PRIMARY,
            },
        );
    }

    draw_tab_strip(state, layout, text, t);

    if let Some(divider) = layout.top_bar.strip_divider_rect {
        t.solid_rect(divider, BORDER);
    }

    for (backend, pill_rect) in &layout.top_bar.backend_pills {
        let active = backend == state.active_backend();
        let hovered = pill_rect.contains(t.hover_pos.0, t.hover_pos.1);
        let accent = backend_color(backend);
        let fill = if active || hovered { ELEVATED } else { SURFACE };
        let border = if active { accent } else { BORDER };
        let label_col = if active || hovered { accent } else { INK_MUTED };
        t.bordered_rect(*pill_rect, fill, border);
        let label = backend.tab_label();
        let lw = text.measure_width(
            &label,
            state.typography().metadata_font_size,
            state.typography().metadata_line_height,
        );
        let lx = pill_rect.x + ((pill_rect.width - lw) * 0.5).max(4.0);
        t.line(
            text,
            &TextSpanRequest {
                text: &label,
                x: lx,
                y: pill_rect.y + 4.0,
                max_width: pill_rect.width - 8.0,
                font_size: state.typography().metadata_font_size,
                line_height: state.typography().metadata_line_height,
                color: label_col,
            },
        );
    }

    draw_top_bar_status(state, &layout.top_bar, text, t);
    draw_window_controls(&layout.top_bar, *state.typography(), text, t);
}

/// Draws the `20x20` `BeaudyShell` hardware bus emblem directly in the custom window bar.
fn draw_mini_emblem(t: &mut SceneDrawTarget<'_>, r: RectPx) {
    t.bordered_rect(r, VOID, ColorRgba::rgb(0x3E, 0x46, 0x56));
    let ox = r.x + 3.0;
    let oy = r.y + 3.0;
    t.solid_rect(RectPx::new(ox, oy + 1.0, 2.0, 5.0), COBALT);
    t.solid_rect(RectPx::new(ox, oy + 8.0, 2.0, 5.0), PHOSPHOR);
    t.solid_rect(RectPx::new(ox + 3.5, oy + 1.0, 2.5, 12.0), INK_PRIMARY);
    t.solid_rect(RectPx::new(ox + 7.0, oy + 1.0, 6.5, 5.0), COBALT);
    t.solid_rect(RectPx::new(ox + 8.5, oy + 2.5, 3.0, 2.0), SURFACE);
    t.solid_rect(RectPx::new(ox + 7.0, oy + 8.0, 7.0, 5.0), PHOSPHOR);
    t.solid_rect(RectPx::new(ox + 8.5, oy + 9.5, 3.5, 2.0), SURFACE);
    t.solid_rect(RectPx::new(ox + 6.0, oy + 6.2, 4.5, 1.6), AMBER);
}

/// Draws the `…N` counters for tabs hidden on either side of the visible window.
///
/// They are plain muted text with no border or hit area, so they read as labels
/// rather than as more chips to click.
fn draw_overflow_counters(
    strip: &TabStripLayout,
    text: &mut TextEngine,
    t: &mut SceneDrawTarget<'_>,
    typo: Typography,
) {
    if strip.hidden_leading > 0
        && let Some((_, first)) = strip.tabs.first()
    {
        let label = format!("…{}", strip.hidden_leading);
        t.line(
            text,
            &TextSpanRequest {
                text: &label,
                x: first.x - TAB_OVERFLOW_PX + 4.0,
                y: first.y + 4.0,
                max_width: TAB_OVERFLOW_PX - 6.0,
                font_size: typo.metadata_font_size,
                line_height: typo.metadata_line_height,
                color: INK_MUTED,
            },
        );
    }
    if strip.hidden_trailing > 0
        && let Some((_, last)) = strip.tabs.last()
    {
        let label = format!("{}…", strip.hidden_trailing);
        t.line(
            text,
            &TextSpanRequest {
                text: &label,
                x: last.x + last.width + 4.0,
                y: last.y + 4.0,
                max_width: TAB_OVERFLOW_PX - 6.0,
                font_size: typo.metadata_font_size,
                line_height: typo.metadata_line_height,
                color: INK_MUTED,
            },
        );
    }
}

/// Draws the multi-tab strip and its `+` new-tab chip in the custom window bar.
fn draw_tab_strip(
    state: &CockpitState,
    layout: &CockpitLayout,
    text: &mut TextEngine,
    t: &mut SceneDrawTarget<'_>,
) {
    let typo = *state.typography();
    let strip = &layout.top_bar.tab_strip;
    let (hx, hy) = t.hover_pos;

    draw_overflow_counters(strip, text, t, typo);

    for (slot, tab_rect) in &strip.tabs {
        let active = *slot == state.active_tab();
        let hovered = tab_rect.contains(hx, hy);
        let fill = if active || hovered { ELEVATED } else { SURFACE };
        let border = if active { PHOSPHOR } else { BORDER };
        let label_col = if active || hovered {
            INK_PRIMARY
        } else {
            INK_MUTED
        };
        t.bordered_rect(*tab_rect, fill, border);

        // The close zone is part of every chip, so labels keep their place whether
        // or not the `×` is lit.
        let area_w = (tab_rect.width - TAB_CLOSE_ZONE_PX - 8.0).max(4.0);
        let raw = state.tab_titles().get(*slot).map_or("", String::as_str);
        let label = ellipsize(text, raw, area_w, typo);
        let label_w =
            text.measure_width(&label, typo.metadata_font_size, typo.metadata_line_height);
        t.line(
            text,
            &TextSpanRequest {
                text: &label,
                x: tab_rect.x + ((area_w - label_w) * 0.5).max(4.0),
                y: tab_rect.y + 4.0,
                max_width: area_w,
                font_size: typo.metadata_font_size,
                line_height: typo.metadata_line_height,
                color: label_col,
            },
        );

        let close = tab_close_rect(*tab_rect);
        let close_col = if hovered { CRIMSON } else { INK_MUTED };
        t.line(
            text,
            &TextSpanRequest {
                text: "×",
                x: close.x + 4.0,
                y: tab_rect.y + 4.0,
                max_width: close.width - 6.0,
                font_size: typo.metadata_font_size,
                line_height: typo.metadata_line_height,
                color: close_col,
            },
        );
    }

    if let Some(new_rect) = strip.new_tab_rect {
        let hovered = new_rect.contains(hx, hy);
        t.bordered_rect(
            new_rect,
            if hovered { ELEVATED } else { SURFACE },
            if hovered { PHOSPHOR } else { BORDER },
        );
        let plus = "+";
        let plus_w = text.measure_width(plus, typo.metadata_font_size, typo.metadata_line_height);
        t.line(
            text,
            &TextSpanRequest {
                text: plus,
                x: new_rect.x + ((new_rect.width - plus_w) * 0.5).max(2.0),
                y: new_rect.y + 4.0,
                max_width: new_rect.width - 4.0,
                font_size: typo.metadata_font_size,
                line_height: typo.metadata_line_height,
                color: if hovered { PHOSPHOR } else { INK_MUTED },
            },
        );
    }
}

/// Shortens `label` with a trailing `…` until it fits inside `max_w`.
///
/// A label that cannot even fit the ellipsis collapses to an empty string rather
/// than spilling past the chip it belongs to.
fn ellipsize(text: &mut TextEngine, label: &str, max_w: f32, typo: Typography) -> String {
    if max_w <= 0.0 {
        return String::new();
    }
    let size = typo.metadata_font_size;
    let line_height = typo.metadata_line_height;
    if text.measure_width(label, size, line_height) <= max_w {
        return label.to_string();
    }
    let mut kept = String::new();
    for ch in label.chars() {
        let candidate = format!("{kept}{ch}…");
        if text.measure_width(&candidate, size, line_height) > max_w {
            break;
        }
        kept.push(ch);
    }
    if kept.is_empty() && text.measure_width("…", size, line_height) > max_w {
        return String::new();
    }
    kept.push('…');
    kept
}

/// Draws the live hardware LED and status/shortcut hint left of the window controls.
fn draw_top_bar_status(
    state: &CockpitState,
    top_bar: &TopBarLayout,
    text: &mut TextEngine,
    t: &mut SceneDrawTarget<'_>,
) {
    let led_color = if state.alt_screen_active() {
        AMBER
    } else if state.is_running() {
        COBALT
    } else {
        PHOSPHOR
    };
    let status_text = if state.alt_screen_active() {
        "TUI PASS-THROUGH"
    } else if state.is_running() {
        "RUNNING (Ctrl+C interrupt)"
    } else if let Some(seg) = state.plugin_segments().first() {
        &seg.text
    } else {
        "Ctrl+R Search · Ctrl+P Pin"
    };

    // The layout reclaims this band on narrow bars, so the hint must vanish with it
    // instead of landing on top of the backend pills.
    if top_bar.bar_rect.width < STATUS_MIN_BAR_PX {
        return;
    }
    let right_limit = top_bar.min_btn_rect.x - 16.0;
    let status_x = (right_limit - 230.0).max(top_bar.bar_rect.x + top_bar.bar_rect.width * 0.48);
    if status_x + 40.0 >= right_limit {
        return;
    }
    t.solid_rect(
        RectPx::new(status_x - 14.0, top_bar.bar_rect.y + 15.0, 8.0, 8.0),
        led_color,
    );
    t.line(
        text,
        &TextSpanRequest {
            text: status_text,
            x: status_x,
            y: top_bar.bar_rect.y + 11.0,
            max_width: right_limit - status_x,
            font_size: state.typography().metadata_font_size,
            line_height: state.typography().metadata_line_height,
            color: INK_MUTED,
        },
    );
}

/// Renders custom minimize, maximize/restore, and close buttons on the window bar right edge.
fn draw_window_controls(
    top_bar: &TopBarLayout,
    typo: Typography,
    text: &mut TextEngine,
    t: &mut SceneDrawTarget<'_>,
) {
    let (hx, hy) = t.hover_pos;

    let min_hover = top_bar.min_btn_rect.contains(hx, hy);
    t.bordered_rect(
        top_bar.min_btn_rect,
        if min_hover { ELEVATED } else { SURFACE },
        BORDER,
    );
    let mr = top_bar.min_btn_rect;
    t.solid_rect(
        RectPx::new(mr.x + 12.0, mr.y + mr.height - 8.0, 10.0, 1.5),
        if min_hover { INK_PRIMARY } else { INK_MUTED },
    );

    let max_hover = top_bar.max_btn_rect.contains(hx, hy);
    t.bordered_rect(
        top_bar.max_btn_rect,
        if max_hover { ELEVATED } else { SURFACE },
        BORDER,
    );
    let xr = top_bar.max_btn_rect;
    draw_rect_outline(
        t,
        RectPx::new(xr.x + 12.0, xr.y + 7.0, 10.0, 10.0),
        1.5,
        if max_hover { INK_PRIMARY } else { INK_MUTED },
    );

    let close_hover = top_bar.close_btn_rect.contains(hx, hy);
    t.bordered_rect(
        top_bar.close_btn_rect,
        if close_hover { CRIMSON } else { SURFACE },
        if close_hover { CRIMSON } else { BORDER },
    );
    let cr = top_bar.close_btn_rect;
    let xw = text.measure_width("X", typo.output_font_size, typo.output_line_height);
    t.line(
        text,
        &TextSpanRequest {
            text: "X",
            x: cr.x + (cr.width - xw) * 0.5,
            y: cr.y + 3.0,
            max_width: cr.width,
            font_size: typo.output_font_size,
            line_height: typo.output_line_height,
            color: if close_hover { VOID } else { CRIMSON },
        },
    );
}

/// Renders the scrollable command block canvas or onboarding panel when empty.
fn draw_canvas(
    state: &CockpitState,
    layout: &CockpitLayout,
    text: &mut TextEngine,
    t: &mut SceneDrawTarget<'_>,
) {
    let canvas = layout.canvas_rect;
    if layout.blocks.is_empty() {
        draw_empty_state(canvas, *state.typography(), text, t);
        return;
    }

    for block_layout in &layout.blocks {
        if block_layout.card_rect.y + block_layout.card_rect.height < canvas.y
            || block_layout.card_rect.y > canvas.y + canvas.height
        {
            continue;
        }
        if let Some(block) = state.blocks().get(block_layout.block_index) {
            draw_block_card(state, block, block_layout, &mut (text, t));
        }
    }

    if let (Some(track), Some(thumb)) = (layout.scrollbar_track, layout.scrollbar_thumb) {
        t.solid_rect(track, SCROLLBAR_TRACK);
        t.solid_rect(thumb, SCROLLBAR_THUMB);
    }
}

/// Renders a quiet welcome panel when no unpinned command blocks exist yet.
fn draw_empty_state(
    canvas: RectPx,
    typo: Typography,
    text: &mut TextEngine,
    t: &mut SceneDrawTarget<'_>,
) {
    let row_h = typo.output_line_height + 4.0;
    let rows = SHORTCUTS.len().div_ceil(2);
    let box_w = 660.0_f32.min(canvas.width - 24.0);
    let box_h = 18.0 + f32::from(u16::try_from(rows + 2).unwrap_or(u16::MAX)) * row_h + 8.0;
    let box_x = canvas.x + (canvas.width - box_w) * 0.5;
    let box_y = canvas.y + (canvas.height - box_h).max(0.0) * 0.35;
    let card = RectPx::new(box_x, box_y, box_w, box_h);
    t.bordered_rect(card, SURFACE, BORDER);
    t.solid_rect(RectPx::new(card.x, card.y, 2.0, card.height), PHOSPHOR);

    let header = [
        ("BEAUDYSHELL READY", PHOSPHOR, typo.metadata_font_size),
        (
            "Type a command below, or prefix with wsl: / ps: / cmd: / bash:",
            INK_PRIMARY,
            typo.output_font_size,
        ),
    ];
    let mut y = card.y + 18.0;
    for (msg, col, size) in header {
        t.line(
            text,
            &TextSpanRequest {
                text: msg,
                x: card.x + 18.0,
                y,
                max_width: card.width - 32.0,
                font_size: size,
                line_height: typo.output_line_height,
                color: col,
            },
        );
        y += row_h;
    }
    let col_w = (card.width - 36.0) * 0.5;
    for row in 0..rows {
        for col in 0..2 {
            let Some((keys, desc)) = SHORTCUTS.get(row * 2 + col) else {
                break;
            };
            let line = format!("  {keys:<14} {desc}");
            t.line(
                text,
                &TextSpanRequest {
                    text: &line,
                    x: card.x + 18.0 + col_w * f32::from(u8::try_from(col).unwrap_or(0)),
                    y,
                    max_width: col_w - 6.0,
                    font_size: typo.output_font_size,
                    line_height: typo.output_line_height,
                    color: INK_MUTED,
                },
            );
        }
        y += row_h;
    }
}

/// Renders an atomic command block card with raised header strip, action chips, and `ANSI` body.
fn draw_block_card(
    state: &CockpitState,
    block: &CommandBlock,
    layout: &BlockLayout,
    ctx: &mut (&mut TextEngine, &mut SceneDrawTarget<'_>),
) {
    let (text, t) = (&mut *ctx.0, &mut *ctx.1);
    let border_col = if layout.focused { COBALT } else { BORDER };
    let fill_col = if layout.focused { ELEVATED } else { SURFACE };
    t.bordered_rect(layout.card_rect, fill_col, border_col);

    let accent = status_color(block.status);
    t.solid_rect(
        RectPx::new(
            layout.card_rect.x,
            layout.card_rect.y,
            2.0,
            layout.card_rect.height,
        ),
        accent,
    );
    draw_block_header(state, block, layout, &mut (text, t));

    let cmd_line = format!("$ {}", block.command_text);
    t.line(
        text,
        &TextSpanRequest {
            text: &cmd_line,
            x: layout.body_rect.x,
            y: layout.body_rect.y,
            max_width: layout.body_rect.width,
            font_size: state.typography().output_font_size,
            line_height: state.typography().output_line_height,
            color: INK_PRIMARY,
        },
    );

    draw_block_output_body(state, block, layout, &mut (text, t));
}

/// Renders a block's wrapped `ANSI` output body plus any active drag-selection highlight boxes.
fn draw_block_output_body(
    state: &CockpitState,
    block: &CommandBlock,
    layout: &BlockLayout,
    ctx: &mut (&mut TextEngine, &mut SceneDrawTarget<'_>),
) {
    if block.output.is_empty() {
        return;
    }
    let (text, t) = (&mut *ctx.0, &mut *ctx.1);
    let out_y = layout.body_rect.y + state.typography().output_line_height + 2.0;
    let out_h = (layout.card_rect.y + layout.card_rect.height - out_y - 8.0).max(0.0);
    if out_h < state.typography().output_line_height {
        return;
    }

    if let Some(sel) = state.block_selection_range(layout.block_index) {
        let spec = TextBoxSpec {
            origin: (layout.body_rect.x, out_y),
            bounds: (layout.body_rect.width, out_h),
            font_size: state.typography().output_font_size,
            line_height: state.typography().output_line_height,
        };
        for rect in text.selection_rects(&block.output, spec, sel) {
            t.solid_rect(rect, COBALT.with_alpha(80));
        }
    }

    let spans = slice_styled_output(&block.output, &block.style_spans);
    t.rich(
        text,
        &RichLineRequest {
            spans,
            x: layout.body_rect.x,
            y: out_y,
            max_width: layout.body_rect.width,
            max_height: out_h,
            font_size: state.typography().output_font_size,
            line_height: state.typography().output_line_height,
        },
    );
}

/// Renders the raised metadata header bar and `[MORE]`/`[PIN]`/`[COPY]` chips for one block.
fn draw_block_header(
    state: &CockpitState,
    block: &CommandBlock,
    layout: &BlockLayout,
    ctx: &mut (&mut TextEngine, &mut SceneDrawTarget<'_>),
) {
    let (text, t) = (&mut *ctx.0, &mut *ctx.1);
    let accent = status_color(block.status);
    t.solid_rect(layout.header_rect, HEADER_STRIP);
    t.solid_rect(
        RectPx::new(
            layout.header_rect.x,
            layout.header_rect.y + layout.header_rect.height,
            layout.header_rect.width,
            HAIRLINE_PX,
        ),
        BORDER,
    );

    let exit_str = match block.status {
        CommandStatus::Running => String::from("RUNNING"),
        CommandStatus::Succeeded => format!("{}ms · exit 0", block.duration_ms),
        CommandStatus::Failed { exit_code } => {
            format!("{}ms · exit {exit_code}", block.duration_ms)
        }
        _ => String::from("UNKNOWN"),
    };
    let branch_part = block
        .git_branch
        .as_deref()
        .map_or_else(String::new, |b| format!(" ({b})"));
    let plugin_tag = state
        .block_annotation(block.id)
        .map_or_else(String::new, |a| format!("  [{}]", a.badge));
    let header_left = format!(
        "[{}] {}{}{}",
        block.backend.badge_label(),
        block.cwd,
        branch_part,
        plugin_tag
    );

    let left_anchor = layout
        .expand_btn_rect
        .map_or(layout.pin_btn_rect.x, |r| r.x);
    let left_max = (left_anchor - layout.header_rect.x - 134.0).max(60.0);
    t.line(
        text,
        &TextSpanRequest {
            text: &header_left,
            x: layout.header_rect.x + 10.0,
            y: layout.header_rect.y + 6.0,
            max_width: left_max,
            font_size: state.typography().metadata_font_size,
            line_height: state.typography().metadata_line_height,
            color: backend_color(&block.backend),
        },
    );
    t.line(
        text,
        &TextSpanRequest {
            text: &exit_str,
            x: left_anchor - 126.0,
            y: layout.header_rect.y + 6.0,
            max_width: 118.0,
            font_size: state.typography().metadata_font_size,
            line_height: state.typography().metadata_line_height,
            color: accent,
        },
    );

    if let Some(expand_rect) = layout.expand_btn_rect {
        draw_chip(
            t,
            text,
            expand_rect,
            ChipStyle {
                label: if block.expanded { "LESS" } else { "MORE" },
                color: INK_MUTED,
                typo: *state.typography(),
            },
        );
    }
    draw_chip(
        t,
        text,
        layout.pin_btn_rect,
        ChipStyle {
            label: if block.pinned { "UNPIN" } else { "PIN" },
            color: if block.pinned { PHOSPHOR } else { INK_MUTED },
            typo: *state.typography(),
        },
    );
    draw_chip(
        t,
        text,
        layout.copy_btn_rect,
        ChipStyle {
            label: "COPY",
            color: INK_MUTED,
            typo: *state.typography(),
        },
    );
}

/// Label, tint, and typography for one header chip button.
#[derive(Clone, Copy)]
struct ChipStyle<'a> {
    /// Button text (`MORE`, `PIN`, `COPY`).
    label: &'a str,
    /// Foreground tint.
    color: ColorRgba,
    /// Active typography scale.
    typo: Typography,
}

/// Renders one compact header chip button with centered label (`MORE`, `PIN`, `COPY`).
fn draw_chip(
    t: &mut SceneDrawTarget<'_>,
    text: &mut TextEngine,
    rect: RectPx,
    style: ChipStyle<'_>,
) {
    let hovered = rect.contains(t.hover_pos.0, t.hover_pos.1);
    t.bordered_rect(rect, if hovered { ELEVATED } else { SURFACE }, BORDER);
    let lw = text.measure_width(
        style.label,
        style.typo.metadata_font_size,
        style.typo.metadata_line_height,
    );
    let lx = rect.x + ((rect.width - lw) * 0.5).max(3.0);
    t.line(
        text,
        &TextSpanRequest {
            text: style.label,
            x: lx,
            y: rect.y + 2.0,
            max_width: rect.width - 4.0,
            font_size: style.typo.metadata_font_size,
            line_height: style.typo.metadata_line_height,
            color: if hovered { INK_PRIMARY } else { style.color },
        },
    );
}

/// Renders the right-hand Telemetry Dock and its pinned live blocks.
fn draw_telemetry_dock(
    state: &CockpitState,
    layout: &CockpitLayout,
    text: &mut TextEngine,
    t: &mut SceneDrawTarget<'_>,
) {
    let Some(dock_rect) = layout.telemetry_dock_rect else {
        return;
    };
    t.bordered_rect(dock_rect, ELEVATED, BORDER);
    t.line(
        text,
        &TextSpanRequest {
            text: "TELEMETRY DOCK",
            x: dock_rect.x + 12.0,
            y: dock_rect.y + 9.0,
            max_width: dock_rect.width - 24.0,
            font_size: state.typography().metadata_font_size,
            line_height: state.typography().metadata_line_height,
            color: PHOSPHOR,
        },
    );
    for pinned in &layout.pinned_blocks {
        if let Some(block) = state.blocks().get(pinned.block_index) {
            draw_block_card(state, block, pinned, &mut (text, t));
        }
    }
}

/// Renders the bottom-docked prompt bar, metadata strip, routing pill, and accurate caret.
fn draw_prompt_dock(
    state: &CockpitState,
    p_layout: &PromptLayout,
    text: &mut TextEngine,
    t: &mut SceneDrawTarget<'_>,
) {
    t.bordered_rect(p_layout.dock_rect, SURFACE, BORDER);
    let strip_color = prompt_strip_color(state.active_backend(), state.analysis().risk.level);
    t.solid_rect(p_layout.accent_strip_rect, strip_color);
    draw_prompt_meta(state, p_layout, text, t);
    draw_prompt_input(state, p_layout, text, t);
}

/// Renders the prompt dock's metadata row, routing pill, or status notice.
fn draw_prompt_meta(
    state: &CockpitState,
    p_layout: &PromptLayout,
    text: &mut TextEngine,
    t: &mut SceneDrawTarget<'_>,
) {
    let branch = state
        .git_branch()
        .map_or_else(String::new, |b| format!(" · {b}"));
    let meta = format!(
        "{} · {}{}",
        state.active_backend().badge_label(),
        state.cwd_display(),
        branch
    );
    let meta_max_w = p_layout
        .routing_pill_rect
        .map_or(p_layout.meta_rect.width, |pill| {
            (pill.x - p_layout.meta_rect.x - 10.0).max(60.0)
        });
    t.line(
        text,
        &TextSpanRequest {
            text: &meta,
            x: p_layout.meta_rect.x,
            y: p_layout.meta_rect.y + 2.0,
            max_width: meta_max_w,
            font_size: state.typography().metadata_font_size,
            line_height: state.typography().metadata_line_height,
            color: INK_MUTED,
        },
    );

    if let (Some(pill_rect), Some(pill)) = (
        p_layout.routing_pill_rect,
        state.analysis().routing.as_ref(),
    ) {
        t.bordered_rect(pill_rect, ELEVATED, AMBER);
        t.line(
            text,
            &TextSpanRequest {
                text: &pill.label,
                x: pill_rect.x + 8.0,
                y: pill_rect.y + 2.0,
                max_width: pill_rect.width - 14.0,
                font_size: state.typography().metadata_font_size,
                line_height: state.typography().metadata_line_height,
                color: AMBER,
            },
        );
    } else if let Some(notice) = state.status_notice() {
        let notice_x = p_layout.meta_rect.x + (p_layout.meta_rect.width - 240.0).max(0.0);
        t.line(
            text,
            &TextSpanRequest {
                text: notice,
                x: notice_x,
                y: p_layout.meta_rect.y + 2.0,
                max_width: 240.0,
                font_size: state.typography().metadata_font_size,
                line_height: state.typography().metadata_line_height,
                color: PHOSPHOR,
            },
        );
    }
}

/// Renders the syntax-highlighted prompt text, selection highlight, ghost suffix, and caret.
fn draw_prompt_input(
    state: &CockpitState,
    p_layout: &PromptLayout,
    text: &mut TextEngine,
    t: &mut SceneDrawTarget<'_>,
) {
    let typo = state.typography();
    let strip_color = prompt_strip_color(state.active_backend(), state.analysis().risk.level);
    let prompt = state.prompt_text();
    let clamped = state.cursor_byte().min(prompt.len());
    let prefix = format!("$ {}", prompt.get(..clamped).unwrap_or(""));
    let caret_rel = text.measure_width(&prefix, typo.prompt_font_size, typo.prompt_line_height);
    let max_visible_w = (p_layout.input_rect.width - 12.0).max(40.0);
    let h_scroll = (caret_rel - max_visible_w).max(0.0);

    if let Some(sel) = state.prompt_selection_range() {
        let before = format!("$ {}", prompt.get(..sel.start).unwrap_or(""));
        let thru = format!("$ {}", prompt.get(..sel.end).unwrap_or(""));
        let x0 = text.measure_width(&before, typo.prompt_font_size, typo.prompt_line_height);
        let x1 = text.measure_width(&thru, typo.prompt_font_size, typo.prompt_line_height);
        t.solid_rect(
            RectPx::new(
                p_layout.input_rect.x + x0 - h_scroll,
                p_layout.input_rect.y + 1.0,
                (x1 - x0).max(4.0),
                typo.prompt_line_height - 2.0,
            ),
            COBALT.with_alpha(80),
        );
    }

    let caret_x = p_layout.input_rect.x + caret_rel - h_scroll;
    t.solid_rect(
        RectPx::new(
            caret_x,
            p_layout.input_rect.y + 2.0,
            2.0,
            typo.prompt_line_height - 4.0,
        ),
        strip_color,
    );

    for range in &state.analysis().risk.danger_ranges {
        let s = range.start.min(prompt.len());
        let e = range.end.clamp(s, prompt.len());
        let before = format!("$ {}", prompt.get(..s).unwrap_or(""));
        let thru = format!("$ {}", prompt.get(..e).unwrap_or(""));
        let x0 = text.measure_width(&before, typo.prompt_font_size, typo.prompt_line_height);
        let x1 = text.measure_width(&thru, typo.prompt_font_size, typo.prompt_line_height);
        t.solid_rect(
            RectPx::new(
                p_layout.input_rect.x + x0 - h_scroll,
                p_layout.input_rect.y + typo.prompt_line_height - 2.0,
                (x1 - x0).max(6.0),
                2.0,
            ),
            CRIMSON,
        );
    }

    let mut spans: Vec<(&str, ColorRgba, bool)> = Vec::new();
    spans.push(("$ ", PHOSPHOR, true));
    let mut pos = 0_usize;
    for span in &state.analysis().spans {
        if span.range.start > pos
            && let Some(gap) = prompt.get(pos..span.range.start)
        {
            spans.push((gap, INK_PRIMARY, false));
        }
        if let Some(tok) = prompt.get(span.range.clone()) {
            spans.push((tok, span_color(span.kind, span.warning), false));
            pos = span.range.end;
        }
    }
    if pos < prompt.len()
        && let Some(tail) = prompt.get(pos..)
    {
        spans.push((tail, INK_PRIMARY, false));
    }
    if let Some(ghost) = state.ghost_text() {
        spans.push((ghost, INK_MUTED, false));
    }

    t.rich(
        text,
        &RichLineRequest {
            spans,
            x: p_layout.input_rect.x - h_scroll,
            y: p_layout.input_rect.y,
            max_width: p_layout.input_rect.width + h_scroll + 32.0,
            max_height: typo.prompt_line_height * 1.5,
            font_size: typo.prompt_font_size,
            line_height: typo.prompt_line_height,
        },
    );
}

/// Renders floating Argument Lens and `Ctrl+R` history search overlays above the prompt dock.
fn draw_overlays(
    state: &CockpitState,
    p_layout: &PromptLayout,
    text: &mut TextEngine,
    t: &mut SceneDrawTarget<'_>,
) {
    if let (Some(overlay), true) = (p_layout.history_overlay_rect, state.history_search_open()) {
        t.bordered_rect(overlay, ELEVATED, COBALT);
        t.line(
            text,
            &TextSpanRequest {
                text: "HISTORY SEARCH (Up/Down select · Enter fill · Esc close)",
                x: overlay.x + 10.0,
                y: overlay.y + 6.0,
                max_width: overlay.width - 20.0,
                font_size: state.typography().metadata_font_size,
                line_height: state.typography().metadata_line_height,
                color: COBALT,
            },
        );
        for (idx, (entry, row_rect)) in state
            .search_results()
            .iter()
            .zip(p_layout.history_item_rects.iter())
            .enumerate()
        {
            let selected = idx == state.search_selected_index();
            if selected {
                t.bordered_rect(*row_rect, SURFACE, COBALT);
            }
            let line = format!("[{}] {}", entry.backend, entry.command_text);
            t.line(
                text,
                &TextSpanRequest {
                    text: &line,
                    x: row_rect.x + 8.0,
                    y: row_rect.y + 3.0,
                    max_width: row_rect.width - 16.0,
                    font_size: state.typography().output_font_size,
                    line_height: state.typography().output_line_height,
                    color: if selected { INK_PRIMARY } else { INK_MUTED },
                },
            );
        }
    }

    if let (Some(lens_rect), Some(lens)) = (p_layout.lens_rect, state.argument_lens()) {
        t.bordered_rect(lens_rect, ELEVATED, PHOSPHOR);
        let mut y = lens_rect.y + 8.0;
        for (idx, entry) in lens.entries.iter().enumerate() {
            let selected = idx == lens.selected;
            if selected {
                t.bordered_rect(
                    RectPx::new(
                        lens_rect.x + 4.0,
                        y - 2.0,
                        lens_rect.width - 8.0,
                        state.typography().output_line_height,
                    ),
                    SURFACE,
                    COBALT,
                );
            }
            let line = format!("{}  {}", entry.flag, entry.summary);
            t.line(
                text,
                &TextSpanRequest {
                    text: &line,
                    x: lens_rect.x + 10.0,
                    y,
                    max_width: lens_rect.width - 20.0,
                    font_size: state.typography().output_font_size,
                    line_height: state.typography().output_line_height,
                    color: if selected { INK_PRIMARY } else { PHOSPHOR },
                },
            );
            y += state.typography().output_line_height;
        }
    }
}

/// Converts a logical [`RectPx`] into physical `[x, y, width, height]` `u32` bounds.
fn scale_rect_u32(rect: RectPx, scale: f32) -> [u32; 4] {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    {
        let x = (rect.x * scale).max(0.0).floor() as u32;
        let y = (rect.y * scale).max(0.0).floor() as u32;
        let w = (rect.width * scale).max(0.0).ceil() as u32;
        let h = (rect.height * scale).max(0.0).ceil() as u32;
        [x, y, w, h]
    }
}
