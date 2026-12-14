//! @file `layout.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Deterministic block, telemetry dock, prompt bar, and lens geometry engine.
//!
//! @since 13/12/2026

// ---------- IMPORTS
use std::ops::Range;

use bs_core::CommandBlock;

use crate::state::CockpitState;
use crate::theme::{
    METADATA_LINE_HEIGHT, OUTPUT_LINE_HEIGHT, PROMPT_ACCENT_PX, PROMPT_LINE_HEIGHT,
    TELEMETRY_DOCK_WIDTH,
};

// ---------- CONSTANTS
/// Outer viewport margin in logical pixels.
const OUTER_PAD_PX: f32 = 16.0;

/// Vertical gap between stacked command blocks.
const BLOCK_GAP_PX: f32 = 12.0;

/// Inner padding inside each command block card.
const CARD_PAD_PX: f32 = 12.0;

/// Prompt dock fixed vertical padding.
const PROMPT_PAD_PX: f32 = 14.0;

/// Approximate monospace glyph advance width at `14px` for popover placement.
const CHAR_ADVANCE_PX: f32 = 8.4;

/// Maximum lines rendered per inline block card before truncation.
const MAX_INLINE_OUTPUT_LINES: usize = 18;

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

/// Geometry for a single atomic command block card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlockLayout {
    /// Index into [`CockpitState::blocks`].
    pub block_index: usize,
    /// Outer card bounds.
    pub card_rect: RectPx,
    /// Metadata header bounds (`BACKEND · CWD · DURATION · EXIT`).
    pub header_rect: RectPx,
    /// Command and `stdout` body bounds.
    pub body_rect: RectPx,
    /// Whether this block currently holds keyboard focus.
    pub focused: bool,
    /// Whether this block is pinned in the Telemetry Dock.
    pub pinned: bool,
}

/// Geometry for the bottom-docked prompt cockpit, routing pill, and Argument Lens.
#[derive(Clone, Debug, PartialEq)]
pub struct PromptLayout {
    /// Outer prompt dock rectangle.
    pub dock_rect: RectPx,
    /// `2px` left backend/guardrail strip.
    pub accent_strip_rect: RectPx,
    /// Text editing rectangle inside the dock.
    pub input_rect: RectPx,
    /// Optional cross-backend routing pill bounds.
    pub routing_pill_rect: Option<RectPx>,
    /// Optional inline Argument Lens popover bounds.
    pub lens_rect: Option<RectPx>,
    /// Horizontal underline segments for `--bs-crimson` dangerous flags.
    pub danger_underlines: Vec<RectPx>,
}

/// Complete frame geometry computed from [`CockpitState`] and viewport dimensions.
#[derive(Clone, Debug, PartialEq)]
pub struct CockpitLayout {
    /// Main scrollable command-block canvas bounds.
    pub canvas_rect: RectPx,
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
    let safe_w = width.max(320.0);
    let safe_h = height.max(240.0);

    let prompt_height = compute_prompt_height(state);
    let prompt_y = (safe_h - prompt_height - OUTER_PAD_PX).max(OUTER_PAD_PX);

    let has_pinned = state.blocks().iter().any(|b| b.pinned);
    let dock_w = if has_pinned && safe_w > 780.0 {
        TELEMETRY_DOCK_WIDTH
    } else {
        0.0
    };

    let dock_gap = if dock_w > 0.0 { dock_w + 12.0 } else { 0.0 };
    let main_w = (safe_w - OUTER_PAD_PX * 2.0 - dock_gap).max(200.0);
    let canvas_rect = RectPx::new(
        OUTER_PAD_PX,
        OUTER_PAD_PX,
        main_w,
        (prompt_y - OUTER_PAD_PX - 12.0).max(80.0),
    );

    let telemetry_dock_rect = if dock_w > 0.0 {
        Some(RectPx::new(
            canvas_rect.x + canvas_rect.width + 12.0,
            OUTER_PAD_PX,
            dock_w,
            canvas_rect.height,
        ))
    } else {
        None
    };

    let blocks = layout_main_blocks(state, canvas_rect);
    let pinned_blocks =
        telemetry_dock_rect.map_or_else(Vec::new, |dock| layout_pinned_blocks(state, dock));

    let prompt = layout_prompt(state, canvas_rect, prompt_y, prompt_height);

    CockpitLayout {
        canvas_rect,
        telemetry_dock_rect,
        blocks,
        pinned_blocks,
        prompt,
    }
}

/// Computes the prompt dock height, expanding slightly for search results or warnings.
fn compute_prompt_height(state: &CockpitState) -> f32 {
    let base = PROMPT_PAD_PX * 2.0 + METADATA_LINE_HEIGHT + PROMPT_LINE_HEIGHT + 6.0;
    if state.history_search_open() {
        base + 110.0
    } else {
        base
    }
}

/// Computes stacked card layouts for unpinned blocks inside `canvas_rect`.
fn layout_main_blocks(state: &CockpitState, canvas: RectPx) -> Vec<BlockLayout> {
    let mut layouts = Vec::new();
    let mut cursor_y = canvas.y - state.scroll_offset_px();

    for (idx, block) in state.blocks().iter().enumerate() {
        if block.pinned {
            continue;
        }
        let card_h = estimate_block_height(block);
        let card_rect = RectPx::new(canvas.x, cursor_y, canvas.width, card_h);
        let header_rect = RectPx::new(
            card_rect.x + CARD_PAD_PX,
            card_rect.y + 8.0,
            (card_rect.width - CARD_PAD_PX * 2.0).max(40.0),
            METADATA_LINE_HEIGHT,
        );
        let body_y = header_rect.y + header_rect.height + 6.0;
        let body_rect = RectPx::new(
            card_rect.x + CARD_PAD_PX,
            body_y,
            header_rect.width,
            (card_h - (body_y - card_rect.y) - CARD_PAD_PX).max(OUTPUT_LINE_HEIGHT),
        );

        layouts.push(BlockLayout {
            block_index: idx,
            card_rect,
            header_rect,
            body_rect,
            focused: state.focused_block_index() == Some(idx),
            pinned: false,
        });

        cursor_y += card_h + BLOCK_GAP_PX;
    }

    layouts
}

/// Computes card layouts for blocks pinned to the right-hand Telemetry Dock.
fn layout_pinned_blocks(state: &CockpitState, dock: RectPx) -> Vec<BlockLayout> {
    let mut layouts = Vec::new();
    let mut cursor_y = dock.y + 32.0;

    for (idx, block) in state.blocks().iter().enumerate() {
        if !block.pinned {
            continue;
        }
        let card_h = estimate_block_height(block).min(240.0);
        let card_rect = RectPx::new(
            dock.x + 8.0,
            cursor_y,
            (dock.width - 16.0).max(60.0),
            card_h,
        );
        let header_rect = RectPx::new(
            card_rect.x + 8.0,
            card_rect.y + 6.0,
            (card_rect.width - 16.0).max(40.0),
            METADATA_LINE_HEIGHT,
        );
        let body_y = header_rect.y + header_rect.height + 4.0;
        let body_rect = RectPx::new(
            card_rect.x + 8.0,
            body_y,
            header_rect.width,
            (card_h - (body_y - card_rect.y) - 8.0).max(OUTPUT_LINE_HEIGHT),
        );

        layouts.push(BlockLayout {
            block_index: idx,
            card_rect,
            header_rect,
            body_rect,
            focused: state.focused_block_index() == Some(idx),
            pinned: true,
        });
        cursor_y += card_h + 10.0;
    }

    layouts
}

/// Computes prompt dock, routing pill, Argument Lens, and destructive flag underline bounds.
fn layout_prompt(
    state: &CockpitState,
    canvas: RectPx,
    prompt_y: f32,
    prompt_h: f32,
) -> PromptLayout {
    let dock_rect = RectPx::new(canvas.x, prompt_y, canvas.width, prompt_h);
    let accent_strip_rect =
        RectPx::new(dock_rect.x, dock_rect.y, PROMPT_ACCENT_PX, dock_rect.height);
    let input_x = dock_rect.x + CARD_PAD_PX + PROMPT_ACCENT_PX;
    let input_y = dock_rect.y + PROMPT_PAD_PX + METADATA_LINE_HEIGHT + 4.0;
    let input_rect = RectPx::new(
        input_x,
        input_y,
        (dock_rect.width - CARD_PAD_PX * 2.0).max(80.0),
        PROMPT_LINE_HEIGHT,
    );

    let routing_pill_rect = state.analysis().routing.as_ref().map(|pill| {
        let pill_w = u16::try_from(pill.label.chars().count())
            .map_or(280.0, |c| f32::from(c) * 7.6 + 20.0)
            .min(input_rect.width * 0.55);
        RectPx::new(
            input_rect.x + input_rect.width - pill_w,
            input_rect.y - 2.0,
            pill_w,
            PROMPT_LINE_HEIGHT + 4.0,
        )
    });

    let lens_rect = state.argument_lens().map(|lens| {
        let col = byte_offset_to_chars(state.prompt_text(), lens.anchor_byte);
        let col_f = u16::try_from(col).map_or(0.0, f32::from);
        let lens_w = 340.0_f32.min(dock_rect.width - 24.0);
        let rows_f = u16::try_from(lens.entries.len().max(1)).map_or(1.0, f32::from);
        let lens_h = rows_f * OUTPUT_LINE_HEIGHT + 16.0;
        let max_x = dock_rect.x + dock_rect.width - lens_w;
        let lens_x = (input_rect.x + col_f * CHAR_ADVANCE_PX).clamp(dock_rect.x, max_x);
        // Anchor directly above the bottom prompt dock so it stays visible on screen.
        let lens_y = (dock_rect.y - lens_h - 6.0).max(OUTER_PAD_PX);
        RectPx::new(lens_x, lens_y, lens_w, lens_h)
    });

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
        input_rect,
        routing_pill_rect,
        lens_rect,
        danger_underlines,
    }
}

/// Converts a byte range inside `text` to an underline rectangle along `input_rect`.
fn range_to_underline(text: &str, range: &Range<usize>, input_rect: RectPx) -> RectPx {
    let start_chars = byte_offset_to_chars(text, range.start);
    let end_chars = byte_offset_to_chars(text, range.end);
    let start_f = u16::try_from(start_chars).map_or(0.0, f32::from);
    let len_f = u16::try_from(end_chars.saturating_sub(start_chars).max(1)).map_or(1.0, f32::from);
    // Offset by 2 characters for the leading "$ " prompt prefix.
    let x = input_rect.x + (start_f + 2.0) * CHAR_ADVANCE_PX;
    RectPx::new(
        x,
        input_rect.y + PROMPT_LINE_HEIGHT - 2.0,
        len_f * CHAR_ADVANCE_PX,
        2.0,
    )
}

/// Counts UTF-8 characters up to `byte_offset`.
fn byte_offset_to_chars(text: &str, byte_offset: usize) -> usize {
    let clamped = byte_offset.min(text.len());
    text.get(..clamped).map_or(0, |slice| slice.chars().count())
}

/// Estimates card height from the command line plus visible output lines.
fn estimate_block_height(block: &CommandBlock) -> f32 {
    let out_lines = block.output.lines().count().min(MAX_INLINE_OUTPUT_LINES);
    let total_lines = 1 + out_lines;
    let lines_f = u16::try_from(total_lines).map_or(1.0, f32::from);
    8.0 + METADATA_LINE_HEIGHT + 6.0 + lines_f * OUTPUT_LINE_HEIGHT + CARD_PAD_PX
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
    fn computes_telemetry_dock_when_a_block_is_pinned() -> Result<(), Box<dyn std::error::Error>> {
        let clock = Arc::new(FakeClock::new(1_000));
        let mut state = CockpitState::new(clock)?;
        state.insert_char('l');
        state.insert_char('s');
        let _ = state.submit_command();
        state.apply(CockpitAction::TogglePinFocused);

        let layout = compute_layout(&state, 1280.0, 800.0);
        assert!(layout.telemetry_dock_rect.is_some());
        assert_eq!(layout.pinned_blocks.len(), 1);
        assert_eq!(layout.blocks.len(), 0, "expected no blocks");
        assert_eq!(layout.prompt.accent_strip_rect.width, PROMPT_ACCENT_PX);
        let _ = BackendTarget::default_for_host();
        Ok(())
    }
}
