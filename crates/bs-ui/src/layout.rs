//! @file `layout.rs`
//!
//! @version 0.2.2
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Deterministic custom window bar, block, scrollbar, telemetry dock, prompt, and overlay geometry.
//!
//! @since 13/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use std::ops::Range;

use bs_core::{BackendTarget, CommandBlock};

use crate::state::CockpitState;
use crate::theme::{
    METADATA_LINE_HEIGHT, OUTPUT_LINE_HEIGHT, PROMPT_ACCENT_PX, PROMPT_LINE_HEIGHT,
    TELEMETRY_DOCK_WIDTH, TOP_BAR_HEIGHT,
};

// ---------- CONSTANTS
/// Outer viewport margin in logical pixels.
const OUTER_PAD_PX: f32 = 14.0;

/// Vertical gap between stacked command blocks.
const BLOCK_GAP_PX: f32 = 10.0;

/// Inner padding inside each command block card.
const CARD_PAD_PX: f32 = 12.0;

/// Height of the raised card header bar strip.
const CARD_HEADER_HEIGHT: f32 = 28.0;

/// Prompt dock fixed vertical padding.
const PROMPT_PAD_PX: f32 = 12.0;

/// Approximate monospace glyph advance width at `14px` for fallback calculations.
const CHAR_ADVANCE_PX: f32 = 8.4;

/// Approximate monospace glyph advance width at `13px` for line-wrap estimation.
const OUTPUT_ADVANCE_PX: f32 = 7.8;

/// Maximum preview lines rendered per collapsed block card.
pub const MAX_PREVIEW_LINES: usize = 20;

/// Maximum lines rendered per expanded block card.
pub const MAX_EXPANDED_LINES: usize = 200;

/// Vertical scrollbar width inside `canvas_rect`.
const SCROLLBAR_WIDTH_PX: f32 = 6.0;

// ---------- TYPES
/// Axis-aligned rectangle in logical pixel coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RectPx {
    /// Left coordinate.
    pub x: f32,
    /// Top coordinate.
    pub y: f32,
    /// Rectangle width.
    pub width: f32,
    /// Rectangle height.
    pub height: f32,
}

/// Geometry for the custom frameless window bar, emblem, backend pills, and window buttons.
#[derive(Clone, Debug, PartialEq)]
pub struct TopBarLayout {
    /// Full custom titlebar bounds.
    pub bar_rect: RectPx,
    /// Mini `BeaudyShell` hardware emblem bounds on the left.
    pub logo_rect: RectPx,
    /// Clickable backend switcher pills.
    pub backend_pills: Vec<(BackendTarget, RectPx)>,
    /// Minimize window button bounds.
    pub min_btn_rect: RectPx,
    /// Maximize / restore window button bounds.
    pub max_btn_rect: RectPx,
    /// Close window button bounds.
    pub close_btn_rect: RectPx,
}

/// Geometry for a single atomic command block card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlockLayout {
    /// Index into [`CockpitState::blocks`].
    pub block_index: usize,
    /// Outer card bounds.
    pub card_rect: RectPx,
    /// Raised metadata header bar bounds.
    pub header_rect: RectPx,
    /// Command and `stdout` body bounds.
    pub body_rect: RectPx,
    /// Clickable `[PIN]` action bounds inside `header_rect`.
    pub pin_btn_rect: RectPx,
    /// Clickable `[COPY]` action bounds inside `header_rect`.
    pub copy_btn_rect: RectPx,
    /// Optional `[MORE]`/`[LESS]` toggle bounds shown only when output overflows or is expanded.
    pub expand_btn_rect: Option<RectPx>,
    /// Whether this block currently holds keyboard focus.
    pub focused: bool,
    /// Whether this block is pinned in the Telemetry Dock.
    pub pinned: bool,
    /// Whether long output is expanded beyond the preview line cap.
    pub expanded: bool,
}

/// Geometry for the bottom-docked prompt cockpit, routing pill, and overlays.
#[derive(Clone, Debug, PartialEq)]
pub struct PromptLayout {
    /// Outer prompt dock rectangle.
    pub dock_rect: RectPx,
    /// `2px` left backend/guardrail strip.
    pub accent_strip_rect: RectPx,
    /// Metadata row bounds above the input line.
    pub meta_rect: RectPx,
    /// Text editing rectangle inside the dock.
    pub input_rect: RectPx,
    /// Optional cross-backend routing pill bounds (right side of `meta_rect`).
    pub routing_pill_rect: Option<RectPx>,
    /// Optional inline Argument Lens popover bounds.
    pub lens_rect: Option<RectPx>,
    /// Optional `Ctrl+R` history search overlay bounds.
    pub history_overlay_rect: Option<RectPx>,
    /// Individual clickable row rects inside `history_overlay_rect`.
    pub history_item_rects: Vec<RectPx>,
    /// Horizontal underline segments for `--bs-crimson` dangerous flags.
    pub danger_underlines: Vec<RectPx>,
}

/// Complete frame geometry computed from [`CockpitState`] and viewport dimensions.
#[derive(Clone, Debug, PartialEq)]
pub struct CockpitLayout {
    /// Logical `(width, height)` of the frameless window viewport.
    pub viewport_size: (f32, f32),
    /// Custom window bar geometry.
    pub top_bar: TopBarLayout,
    /// Main scrollable command-block canvas bounds.
    pub canvas_rect: RectPx,
    /// Scrollbar track bounds when canvas content exceeds `canvas_rect.height`.
    pub scrollbar_track: Option<RectPx>,
    /// Scrollbar thumb bounds when canvas content exceeds `canvas_rect.height`.
    pub scrollbar_thumb: Option<RectPx>,
    /// Total height of all unpinned blocks in pixels.
    pub content_height: f32,
    /// Maximum vertical scroll offset in pixels.
    pub max_scroll_px: f32,
    /// Clamped/followed scroll offset used for this frame.
    pub effective_scroll_px: f32,
    /// Optional right-hand Telemetry Dock bounds when pinned watchers exist.
    pub telemetry_dock_rect: Option<RectPx>,
    /// Main canvas block card layouts.
    pub blocks: Vec<BlockLayout>,
    /// Pinned watcher block layouts inside the Telemetry Dock.
    pub pinned_blocks: Vec<BlockLayout>,
    /// Bottom prompt dock layout.
    pub prompt: PromptLayout,
}

// ---------- METHODS
impl RectPx {
    /// Creates a new [`RectPx`].
    #[must_use]
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Returns `true` when `(px, py)` lies inside the rectangle.
    #[must_use]
    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.width && py >= self.y && py <= self.y + self.height
    }
}

// ---------- FUNCTIONS
/// Computes deterministic cockpit layout rectangles for a viewport of `width` x `height`.
#[must_use]
pub fn compute_layout(state: &CockpitState, width: f32, height: f32) -> CockpitLayout {
    let safe_w = width.max(360.0);
    let safe_h = height.max(280.0);

    let top_bar = layout_top_bar(safe_w);
    let prompt_height = PROMPT_PAD_PX * 2.0 + METADATA_LINE_HEIGHT + PROMPT_LINE_HEIGHT + 8.0;
    let prompt_y = (safe_h - prompt_height - OUTER_PAD_PX).max(TOP_BAR_HEIGHT + OUTER_PAD_PX);

    let has_pinned = state.blocks().iter().any(|b| b.pinned);
    let dock_w = if has_pinned && safe_w > 820.0 {
        TELEMETRY_DOCK_WIDTH
    } else {
        0.0
    };
    let dock_gap = if dock_w > 0.0 { dock_w + 12.0 } else { 0.0 };

    let canvas_top = top_bar.bar_rect.y + top_bar.bar_rect.height + 10.0;
    let main_w = (safe_w - OUTER_PAD_PX * 2.0 - dock_gap).max(220.0);
    let canvas_rect = RectPx::new(
        OUTER_PAD_PX,
        canvas_top,
        main_w,
        (prompt_y - canvas_top - 10.0).max(80.0),
    );

    let telemetry_dock_rect = if dock_w > 0.0 {
        Some(RectPx::new(
            canvas_rect.x + canvas_rect.width + 12.0,
            canvas_top,
            dock_w,
            canvas_rect.height,
        ))
    } else {
        None
    };

    let (blocks, content_height, effective_scroll_px) = layout_main_blocks(state, canvas_rect);
    let max_scroll_px = (content_height - canvas_rect.height).max(0.0);
    let (scrollbar_track, scrollbar_thumb) =
        compute_scrollbar(canvas_rect, content_height, effective_scroll_px);

    let pinned_blocks =
        telemetry_dock_rect.map_or_else(Vec::new, |dock| layout_pinned_blocks(state, dock));
    let prompt = layout_prompt(state, canvas_rect, prompt_y, prompt_height);

    CockpitLayout {
        viewport_size: (safe_w, safe_h),
        top_bar,
        canvas_rect,
        scrollbar_track,
        scrollbar_thumb,
        content_height,
        max_scroll_px,
        effective_scroll_px,
        telemetry_dock_rect,
        blocks,
        pinned_blocks,
        prompt,
    }
}

/// Computes the custom frameless window bar, emblem, backend pills, and window buttons.
fn layout_top_bar(viewport_w: f32) -> TopBarLayout {
    let bar_rect = RectPx::new(1.0, 1.0, (viewport_w - 2.0).max(200.0), TOP_BAR_HEIGHT);
    let logo_rect = RectPx::new(bar_rect.x + 12.0, bar_rect.y + 9.0, 20.0, 20.0);

    let btn_w = 34.0;
    let btn_h = 24.0;
    let btn_y = bar_rect.y + (TOP_BAR_HEIGHT - btn_h) * 0.5;
    let close_btn_rect = RectPx::new(
        bar_rect.x + bar_rect.width - btn_w - 8.0,
        btn_y,
        btn_w,
        btn_h,
    );
    let max_btn_rect = RectPx::new(close_btn_rect.x - btn_w - 4.0, btn_y, btn_w, btn_h);
    let min_btn_rect = RectPx::new(max_btn_rect.x - btn_w - 4.0, btn_y, btn_w, btn_h);

    let mut pills = Vec::new();
    let mut px = bar_rect.x + 148.0;
    let py = bar_rect.y + 7.0;
    let pill_h = TOP_BAR_HEIGHT - 14.0;

    for target in BackendTarget::all_for_host() {
        let label_len = u16::try_from(target.badge_label().len()).unwrap_or(4);
        let pill_w = f32::from(label_len) * 8.0 + 18.0;
        if px + pill_w < min_btn_rect.x - 16.0 {
            pills.push((target, RectPx::new(px, py, pill_w, pill_h)));
            px += pill_w + 6.0;
        }
    }
    TopBarLayout {
        bar_rect,
        logo_rect,
        backend_pills: pills,
        min_btn_rect,
        max_btn_rect,
        close_btn_rect,
    }
}

/// Computes stacked card layouts for unpinned blocks plus total height and effective scroll.
fn layout_main_blocks(state: &CockpitState, canvas: RectPx) -> (Vec<BlockLayout>, f32, f32) {
    let card_w = (canvas.width - SCROLLBAR_WIDTH_PX - 6.0).max(180.0);
    let body_w = (card_w - CARD_PAD_PX * 2.0).max(60.0);

    let mut heights = Vec::new();
    let mut total_h = 0.0_f32;
    for (idx, block) in state.blocks().iter().enumerate() {
        if block.pinned {
            continue;
        }
        let (h, has_overflow) = estimate_block_height(block, body_w);
        if !heights.is_empty() {
            total_h += BLOCK_GAP_PX;
        }
        total_h += h;
        heights.push((idx, h, has_overflow));
    }

    let max_scroll = (total_h - canvas.height).max(0.0);
    let effective_scroll = if state.auto_follow_scroll() {
        max_scroll
    } else {
        state.scroll_offset_px().clamp(0.0, max_scroll)
    };

    let mut layouts = Vec::with_capacity(heights.len());
    let mut cursor_y = canvas.y - effective_scroll;
    for (idx, card_h, has_overflow) in heights {
        let block = &state.blocks()[idx];
        let card_rect = RectPx::new(canvas.x, cursor_y, card_w, card_h);
        layouts.push(build_block_layout(
            idx,
            block,
            card_rect,
            (state.focused_block_index() == Some(idx), has_overflow),
        ));
        cursor_y += card_h + BLOCK_GAP_PX;
    }

    (layouts, total_h, effective_scroll)
}

/// Computes card layouts for blocks pinned to the right-hand Telemetry Dock.
fn layout_pinned_blocks(state: &CockpitState, dock: RectPx) -> Vec<BlockLayout> {
    let mut layouts = Vec::new();
    let mut cursor_y = dock.y + 34.0;
    let card_w = (dock.width - 16.0).max(80.0);
    let body_w = (card_w - 16.0).max(40.0);

    for (idx, block) in state.blocks().iter().enumerate() {
        if !block.pinned {
            continue;
        }
        let (est_h, has_overflow) = estimate_block_height(block, body_w);
        let card_h = est_h.min(240.0);
        let card_rect = RectPx::new(dock.x + 8.0, cursor_y, card_w, card_h);
        layouts.push(build_block_layout(
            idx,
            block,
            card_rect,
            (state.focused_block_index() == Some(idx), has_overflow),
        ));
        cursor_y += card_h + 10.0;
    }

    layouts
}

/// Builds inner header, button, and body geometry for a single block card.
fn build_block_layout(
    block_index: usize,
    block: &CommandBlock,
    card_rect: RectPx,
    flags: (bool, bool),
) -> BlockLayout {
    let (focused, has_overflow) = flags;
    let header_rect = RectPx::new(
        card_rect.x + 1.0,
        card_rect.y + 1.0,
        (card_rect.width - 2.0).max(40.0),
        CARD_HEADER_HEIGHT,
    );
    let right_edge = header_rect.x + header_rect.width - 10.0;
    let btn_y = header_rect.y + 5.0;
    let btn_h = 18.0;
    let copy_btn_rect = RectPx::new(right_edge - 44.0, btn_y, 44.0, btn_h);
    let pin_w = if block.pinned { 50.0 } else { 38.0 };
    let pin_btn_rect = RectPx::new(copy_btn_rect.x - pin_w - 6.0, btn_y, pin_w, btn_h);
    let expand_btn_rect = if has_overflow || block.expanded {
        Some(RectPx::new(pin_btn_rect.x - 50.0, btn_y, 44.0, btn_h))
    } else {
        None
    };

    let body_y = header_rect.y + header_rect.height + 8.0;
    let body_rect = RectPx::new(
        card_rect.x + CARD_PAD_PX,
        body_y,
        (card_rect.width - CARD_PAD_PX * 2.0).max(40.0),
        (card_rect.height - (body_y - card_rect.y) - CARD_PAD_PX).max(OUTPUT_LINE_HEIGHT),
    );

    BlockLayout {
        block_index,
        card_rect,
        header_rect,
        body_rect,
        pin_btn_rect,
        copy_btn_rect,
        expand_btn_rect,
        focused,
        pinned: block.pinned,
        expanded: block.expanded,
    }
}

/// Computes vertical scrollbar track and thumb when content overflows `canvas`.
fn compute_scrollbar(
    canvas: RectPx,
    content_height: f32,
    scroll_px: f32,
) -> (Option<RectPx>, Option<RectPx>) {
    if content_height <= canvas.height + 1.0 {
        return (None, None);
    }
    let track = RectPx::new(
        canvas.x + canvas.width - SCROLLBAR_WIDTH_PX,
        canvas.y,
        SCROLLBAR_WIDTH_PX,
        canvas.height,
    );
    let ratio = (canvas.height / content_height).clamp(0.08, 1.0);
    let thumb_h = (track.height * ratio).max(24.0);
    let max_scroll = (content_height - canvas.height).max(1.0);
    let scroll_frac = (scroll_px / max_scroll).clamp(0.0, 1.0);
    let thumb_y = track.y + (track.height - thumb_h) * scroll_frac;
    let thumb = RectPx::new(track.x, thumb_y, track.width, thumb_h);
    (Some(track), Some(thumb))
}

/// Computes prompt dock, routing pill, Argument Lens, and `Ctrl+R` overlay bounds.
fn layout_prompt(
    state: &CockpitState,
    canvas: RectPx,
    prompt_y: f32,
    prompt_h: f32,
) -> PromptLayout {
    let dock_rect = RectPx::new(canvas.x, prompt_y, canvas.width, prompt_h);
    let accent_strip_rect =
        RectPx::new(dock_rect.x, dock_rect.y, PROMPT_ACCENT_PX, dock_rect.height);
    let inner_x = dock_rect.x + CARD_PAD_PX + PROMPT_ACCENT_PX;
    let inner_w = (dock_rect.width - CARD_PAD_PX * 2.0 - PROMPT_ACCENT_PX).max(80.0);

    let meta_rect = RectPx::new(
        inner_x,
        dock_rect.y + 8.0,
        inner_w,
        METADATA_LINE_HEIGHT + 4.0,
    );
    let input_rect = RectPx::new(
        inner_x,
        meta_rect.y + meta_rect.height + 4.0,
        inner_w,
        PROMPT_LINE_HEIGHT,
    );

    let routing_pill_rect = state.analysis().routing.as_ref().map(|pill| {
        let pill_w = u16::try_from(pill.label.chars().count())
            .map_or(220.0, |c| f32::from(c) * 7.2 + 18.0)
            .min(meta_rect.width * 0.5);
        RectPx::new(
            meta_rect.x + meta_rect.width - pill_w,
            meta_rect.y - 1.0,
            pill_w,
            METADATA_LINE_HEIGHT + 4.0,
        )
    });

    let lens_rect = state.argument_lens().map(|lens| {
        let col = byte_offset_to_chars(state.prompt_text(), lens.anchor_byte);
        let col_f = u16::try_from(col).map_or(0.0, f32::from);
        let lens_w = 380.0_f32.min(dock_rect.width - 24.0);
        let rows_f = u16::try_from(lens.entries.len().max(1)).map_or(1.0, f32::from);
        let lens_h = rows_f * OUTPUT_LINE_HEIGHT + 18.0;
        let max_x = dock_rect.x + dock_rect.width - lens_w;
        let lens_x = (input_rect.x + col_f * CHAR_ADVANCE_PX).clamp(dock_rect.x, max_x);
        let lens_y = (dock_rect.y - lens_h - 6.0).max(OUTER_PAD_PX);
        RectPx::new(lens_x, lens_y, lens_w, lens_h)
    });

    let (history_overlay_rect, history_item_rects) = layout_history_overlay(state, dock_rect);
    let danger_underlines = state
        .analysis()
        .risk
        .danger_ranges
        .iter()
        .map(|range| range_to_underline(state.prompt_text(), range, input_rect))
        .collect();

    PromptLayout {
        dock_rect,
        accent_strip_rect,
        meta_rect,
        input_rect,
        routing_pill_rect,
        lens_rect,
        history_overlay_rect,
        history_item_rects,
        danger_underlines,
    }
}

/// Computes the floating `Ctrl+R` history search overlay above `dock_rect`.
fn layout_history_overlay(
    state: &CockpitState,
    dock_rect: RectPx,
) -> (Option<RectPx>, Vec<RectPx>) {
    if !state.history_search_open() {
        return (None, Vec::new());
    }
    let row_count = state.search_results().len().clamp(1, 5);
    let row_h = OUTPUT_LINE_HEIGHT + 6.0;
    let header_h = METADATA_LINE_HEIGHT + 10.0;
    let rows_f = u16::try_from(row_count).map_or(1.0, f32::from);
    let overlay_h = header_h + rows_f * row_h + 10.0;
    let overlay_y = (dock_rect.y - overlay_h - 6.0).max(OUTER_PAD_PX);
    let overlay_rect = RectPx::new(dock_rect.x, overlay_y, dock_rect.width, overlay_h);

    let mut items = Vec::with_capacity(state.search_results().len());
    let mut iy = overlay_rect.y + header_h;
    for _ in state.search_results().iter().take(5) {
        items.push(RectPx::new(
            overlay_rect.x + 8.0,
            iy,
            (overlay_rect.width - 16.0).max(40.0),
            row_h - 2.0,
        ));
        iy += row_h;
    }
    (Some(overlay_rect), items)
}

/// Converts a byte range inside `text` to an underline rectangle along `input_rect`.
fn range_to_underline(text: &str, range: &Range<usize>, input_rect: RectPx) -> RectPx {
    let start_chars = byte_offset_to_chars(text, range.start);
    let end_chars = byte_offset_to_chars(text, range.end);
    let start_f = u16::try_from(start_chars).map_or(0.0, f32::from);
    let len_f = u16::try_from(end_chars.saturating_sub(start_chars).max(1)).map_or(1.0, f32::from);
    let x = input_rect.x + (start_f + 2.0) * CHAR_ADVANCE_PX;
    RectPx::new(
        x,
        input_rect.y + PROMPT_LINE_HEIGHT - 2.0,
        len_f * CHAR_ADVANCE_PX,
        2.0,
    )
}

/// Counts `UTF-8` characters up to `byte_offset`.
fn byte_offset_to_chars(text: &str, byte_offset: usize) -> usize {
    let clamped = byte_offset.min(text.len());
    text.get(..clamped).map_or(0, |slice| slice.chars().count())
}

/// Estimates card height and whether output exceeds the inline preview limit.
fn estimate_block_height(block: &CommandBlock, body_w: f32) -> (f32, bool) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let cols = (body_w / OUTPUT_ADVANCE_PX).floor().max(24.0) as usize;
    let max_lines = if block.expanded {
        MAX_EXPANDED_LINES
    } else {
        MAX_PREVIEW_LINES
    };

    let mut total_wrapped = 0_usize;
    for raw_line in block.output.lines() {
        let len = raw_line.chars().count().max(1);
        total_wrapped += len.div_ceil(cols);
    }

    let exceeds_preview = total_wrapped > MAX_PREVIEW_LINES;
    let visible_out = total_wrapped.min(max_lines);
    let total_lines = 1 + visible_out;
    let lines_f = u16::try_from(total_lines).map_or(1.0, f32::from);
    let height = CARD_HEADER_HEIGHT + 8.0 + lines_f * OUTPUT_LINE_HEIGHT + CARD_PAD_PX + 2.0;
    (height, exceeds_preview)
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{CockpitState, PROMPT_ACCENT_PX, compute_layout};
    use crate::CockpitAction;
    use bs_core::{BackendTarget, FakeClock};
    use std::sync::Arc;

    // HAPPY PATH
    #[test]
    fn computes_telemetry_dock_and_top_bar_pills() -> Result<(), Box<dyn std::error::Error>> {
        let clock = Arc::new(FakeClock::new(1_000));
        let mut state = CockpitState::new(clock)?;
        state.insert_char('l');
        state.insert_char('s');
        let _ = state.submit_command();
        state.apply(CockpitAction::TogglePinFocused);

        let layout = compute_layout(&state, 1280.0, 800.0);
        assert!(layout.telemetry_dock_rect.is_some());
        assert_eq!(layout.pinned_blocks.len(), 1);
        assert_eq!(layout.blocks.len(), 0, "expected no unpinned blocks");
        assert_eq!(layout.prompt.accent_strip_rect.width, PROMPT_ACCENT_PX);
        assert_ne!(
            layout.top_bar.backend_pills.len(),
            0,
            "expected host backend pills"
        );
        let _ = BackendTarget::default_for_host();
        Ok(())
    }
}
