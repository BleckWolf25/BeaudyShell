//! @file `layout.rs`
//!
//! @version 0.2.4
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Deterministic custom window bar, block, scrollbar, telemetry dock, prompt, and overlay geometry.
//!
//! @since 13/12/2026
//! @updated 18/12/2026

// ---------- IMPORTS
use std::ops::Range;

use bs_core::{BackendTarget, CommandBlock};

use crate::state::CockpitState;
use crate::theme::{PROMPT_ACCENT_PX, TELEMETRY_DOCK_WIDTH, TOP_BAR_HEIGHT, Typography};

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

/// Maximum preview lines rendered per collapsed block card.
pub const MAX_PREVIEW_LINES: usize = 20;

/// Maximum lines rendered per expanded block card.
pub const MAX_EXPANDED_LINES: usize = 200;

/// Vertical scrollbar width inside `canvas_rect`.
const SCROLLBAR_WIDTH_PX: f32 = 6.0;

/// Width of the status readout band (LED plus hint text) reserved right of the pills.
const STATUS_BAND_PX: f32 = 254.0;

/// Narrowest bar that still earns the status readout; below it the band is reclaimed.
pub const STATUS_MIN_BAR_PX: f32 = 760.0;

/// Horizontal gap between neighbouring tab chips.
const TAB_GAP_PX: f32 = 6.0;

/// Width of the `+` new-tab chip (its gap is added separately).
const NEW_TAB_CHIP_PX: f32 = 24.0;

/// Narrowest a tab chip shrinks to before tabs start dropping out of the strip.
const TAB_MIN_W_PX: f32 = 40.0;

/// Widest a tab chip grows to, so one long distro name cannot swallow the bar.
const TAB_MAX_W_PX: f32 = 160.0;

/// Width of the `×` close zone reserved inside every chip.
pub const TAB_CLOSE_ZONE_PX: f32 = 18.0;

/// Width reserved on each overflowed side of the strip for its `…N` counter.
pub const TAB_OVERFLOW_PX: f32 = 30.0;

/// Share of the window bar the strip may occupy, so backend pills keep their room.
const TAB_STRIP_MAX_SHARE: f32 = 0.45;

/// Room always left for the backend pill row beside the status band.
const PILLS_MIN_PX: f32 = 120.0;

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

/// Geometry for the multi-tab strip embedded in the custom window bar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TabStripLayout {
    /// Clickable tab chips as `(strip slot, bounds)` pairs.
    ///
    /// Empty while a single tab is open so the bar keeps its original shape.
    pub tabs: Vec<(usize, RectPx)>,
    /// Bounds of the `+` new-tab chip, present only while the strip is visible.
    pub new_tab_rect: Option<RectPx>,
    /// Tabs hidden left of the visible window once the strip overflows.
    pub hidden_leading: usize,
    /// Tabs hidden right of the visible window once the strip overflows.
    pub hidden_trailing: usize,
}

/// Visible run of tab chips chosen by [`tab_chip_window`].
#[derive(Debug)]
struct TabChipWindow {
    /// First strip slot inside the window.
    first: usize,
    /// Chip widths in slot order, starting at [`Self::first`].
    widths: Vec<f32>,
    /// Tabs dropped left of the window.
    hidden_leading: usize,
    /// Tabs dropped right of the window.
    hidden_trailing: usize,
}

/// Geometry for the custom frameless window bar, emblem, backend pills, and window buttons.
#[derive(Clone, Debug, PartialEq)]
pub struct TopBarLayout {
    /// Full custom titlebar bounds.
    pub bar_rect: RectPx,
    /// Mini `BeaudyShell` hardware emblem bounds on the left.
    pub logo_rect: RectPx,
    /// Clickable multi-tab chips rendered when more than one tab is open.
    pub tab_strip: TabStripLayout,
    /// Clickable backend switcher pills.
    pub backend_pills: Vec<(BackendTarget, RectPx)>,
    /// Thin divider separating the tab strip from the backend pills.
    pub strip_divider_rect: Option<RectPx>,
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
    /// Typography scale this layout was computed with (used by hit-testing).
    pub typography: Typography,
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

/// Returns the `×` close zone pinned to the right edge of a tab chip.
///
/// Both the hit-test and the renderer take this from here, so the drawn glyph and
/// the clickable area can never drift apart.
#[must_use]
pub fn tab_close_rect(tab: RectPx) -> RectPx {
    RectPx::new(
        tab.x + tab.width - TAB_CLOSE_ZONE_PX,
        tab.y,
        TAB_CLOSE_ZONE_PX,
        tab.height,
    )
}

// ---------- FUNCTIONS
/// Computes deterministic cockpit layout rectangles for a viewport of `width` x `height`.
#[must_use]
pub fn compute_layout(state: &CockpitState, width: f32, height: f32) -> CockpitLayout {
    let safe_w = width.max(360.0);
    let safe_h = height.max(280.0);
    let typo = *state.typography();

    let top_bar = layout_top_bar(state, safe_w);
    let prompt_height =
        PROMPT_PAD_PX * 2.0 + typo.metadata_line_height + typo.prompt_line_height + 8.0;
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
fn layout_top_bar(state: &CockpitState, viewport_w: f32) -> TopBarLayout {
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

    // The status readout owns the right-hand band, so the strip and the pills stop
    // before it instead of sliding underneath the hint text.
    let right_limit = min_btn_rect.x - 16.0;
    let status_reserve = if bar_rect.width >= STATUS_MIN_BAR_PX {
        STATUS_BAND_PX
    } else {
        0.0
    };
    let content_right = right_limit - status_reserve;

    let titles = state.tab_titles();
    let strip_visible = titles.len() > 1;
    let mut strip = TabStripLayout::default();
    let py = bar_rect.y + 7.0;
    let pill_h = TOP_BAR_HEIGHT - 14.0;

    // The tab strip only appears once a second tab exists; a lone tab keeps the brand wordmark.
    let mut px = bar_rect.x + if strip_visible { 42.0 } else { 148.0 };
    if strip_visible {
        let strip_w = ((content_right - px).min(bar_rect.width * TAB_STRIP_MAX_SHARE)
            - PILLS_MIN_PX)
            .max(0.0);
        let window = tab_chip_window(titles, state.active_tab(), strip_w);
        if window.hidden_leading > 0 {
            strip.hidden_leading = window.hidden_leading;
            px += TAB_OVERFLOW_PX;
        }
        for (offset, width) in window.widths.iter().enumerate() {
            let slot = window.first + offset;
            strip.tabs.push((slot, RectPx::new(px, py, *width, pill_h)));
            px += width + TAB_GAP_PX;
        }
        if window.hidden_trailing > 0 {
            strip.hidden_trailing = window.hidden_trailing;
            px += TAB_OVERFLOW_PX;
        }
        if px + NEW_TAB_CHIP_PX <= content_right {
            strip.new_tab_rect = Some(RectPx::new(px, py, NEW_TAB_CHIP_PX, pill_h));
            px += NEW_TAB_CHIP_PX + TAB_GAP_PX;
        }
    }

    let mut strip_divider_rect = None;
    if strip.new_tab_rect.is_some() {
        px += 4.0;
        strip_divider_rect = Some(RectPx::new(px, py + 4.0, 1.0, pill_h - 8.0));
        px += 1.0 + 8.0;
    }

    let mut pills = Vec::new();
    for target in state.available_backends() {
        let label_len = u16::try_from(target.tab_label().chars().count()).unwrap_or(4);
        let pill_w = f32::from(label_len) * 8.0 + 18.0;
        if px + pill_w < content_right {
            pills.push((target, RectPx::new(px, py, pill_w, pill_h)));
            px += pill_w + 6.0;
        }
    }
    TopBarLayout {
        bar_rect,
        logo_rect,
        tab_strip: strip,
        backend_pills: pills,
        strip_divider_rect,
        min_btn_rect,
        max_btn_rect,
        close_btn_rect,
    }
}

/// Chooses which tab slots the strip can show and how wide each chip is.
///
/// Chips keep their title-derived widths while every tab fits inside `strip_w`.
/// Past that they drop to a uniform minimum and the strip windows around the
/// focused slot, so the active chip is never one of the tabs that disappear.
fn tab_chip_window(titles: &[String], active: usize, strip_w: f32) -> TabChipWindow {
    let count = titles.len();
    let ideal: Vec<f32> = titles
        .iter()
        .map(|title| {
            let chars = f32::from(u16::try_from(title.chars().count()).unwrap_or(8));
            (chars * 7.5 + 26.0).clamp(TAB_MIN_W_PX, TAB_MAX_W_PX)
        })
        .collect();
    let gaps = f32::from(u16::try_from(count.saturating_sub(1)).unwrap_or(u16::MAX)) * TAB_GAP_PX;
    let ideal_total: f32 = ideal.iter().sum::<f32>() + gaps;
    let plus_and_gaps = NEW_TAB_CHIP_PX + TAB_GAP_PX;
    if ideal_total + plus_and_gaps <= strip_w {
        return TabChipWindow {
            first: 0,
            widths: ideal,
            hidden_leading: 0,
            hidden_trailing: 0,
        };
    }

    // Reserve both overflow counters up front so the window never pushes the `+`
    // chip or the pills out of their bands.
    let budget = (strip_w - plus_and_gaps - TAB_OVERFLOW_PX * 2.0).max(TAB_MIN_W_PX);
    let per_chip = TAB_MIN_W_PX + TAB_GAP_PX;
    let mut fit = 1_usize;
    while fit < count
        && f32::from(u16::try_from(fit + 1).unwrap_or(u16::MAX)) * per_chip <= budget + TAB_GAP_PX
    {
        fit += 1;
    }
    let fit_f = f32::from(u16::try_from(fit).unwrap_or(u16::MAX));
    let chip_w = ((budget + TAB_GAP_PX) / fit_f - TAB_GAP_PX).max(TAB_MIN_W_PX);
    let first = active
        .saturating_sub(fit / 2)
        .min(count.saturating_sub(fit));
    TabChipWindow {
        first,
        widths: vec![chip_w; fit],
        hidden_leading: first,
        hidden_trailing: count - (first + fit),
    }
}

/// Computes stacked card layouts for unpinned blocks plus total height and effective scroll.
fn layout_main_blocks(state: &CockpitState, canvas: RectPx) -> (Vec<BlockLayout>, f32, f32) {
    let typo = *state.typography();
    let card_w = (canvas.width - SCROLLBAR_WIDTH_PX - 6.0).max(180.0);
    let body_w = (card_w - CARD_PAD_PX * 2.0).max(60.0);

    let mut heights = Vec::new();
    let mut total_h = 0.0_f32;
    for (idx, block) in state.blocks().iter().enumerate() {
        if block.pinned {
            continue;
        }
        let (h, has_overflow) = estimate_block_height(block, body_w, typo);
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
            &BlockCardCtx {
                focused: state.focused_block_index() == Some(idx),
                has_overflow,
                typo,
            },
        ));
        cursor_y += card_h + BLOCK_GAP_PX;
    }

    (layouts, total_h, effective_scroll)
}

/// Computes card layouts for blocks pinned to the right-hand Telemetry Dock.
fn layout_pinned_blocks(state: &CockpitState, dock: RectPx) -> Vec<BlockLayout> {
    let typo = *state.typography();
    let mut layouts = Vec::new();
    let mut cursor_y = dock.y + 34.0;
    let card_w = (dock.width - 16.0).max(80.0);
    let body_w = (card_w - 16.0).max(40.0);

    for (idx, block) in state.blocks().iter().enumerate() {
        if !block.pinned {
            continue;
        }
        let (est_h, has_overflow) = estimate_block_height(block, body_w, typo);
        let card_h = est_h.min(240.0);
        let card_rect = RectPx::new(dock.x + 8.0, cursor_y, card_w, card_h);
        layouts.push(build_block_layout(
            idx,
            block,
            card_rect,
            &BlockCardCtx {
                focused: state.focused_block_index() == Some(idx),
                has_overflow,
                typo,
            },
        ));
        cursor_y += card_h + 10.0;
    }

    layouts
}

/// Per-card construction context threaded into [`build_block_layout`].
struct BlockCardCtx {
    /// Whether this block holds keyboard focus.
    focused: bool,
    /// Whether the output overflows the inline preview cap.
    has_overflow: bool,
    /// Active typography scale.
    typo: Typography,
}

/// Builds inner header, button, and body geometry for a single block card.
fn build_block_layout(
    block_index: usize,
    block: &CommandBlock,
    card_rect: RectPx,
    ctx: &BlockCardCtx,
) -> BlockLayout {
    let typo = ctx.typo;
    let focused = ctx.focused;
    let has_overflow = ctx.has_overflow;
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
        (card_rect.height - (body_y - card_rect.y) - CARD_PAD_PX).max(typo.output_line_height),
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
        typography: typo,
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
    let typo = *state.typography();
    let dock_rect = RectPx::new(canvas.x, prompt_y, canvas.width, prompt_h);
    let accent_strip_rect =
        RectPx::new(dock_rect.x, dock_rect.y, PROMPT_ACCENT_PX, dock_rect.height);
    let inner_x = dock_rect.x + CARD_PAD_PX + PROMPT_ACCENT_PX;
    let inner_w = (dock_rect.width - CARD_PAD_PX * 2.0 - PROMPT_ACCENT_PX).max(80.0);

    let meta_rect = RectPx::new(
        inner_x,
        dock_rect.y + 8.0,
        inner_w,
        typo.metadata_line_height + 4.0,
    );
    let input_rect = RectPx::new(
        inner_x,
        meta_rect.y + meta_rect.height + 4.0,
        inner_w,
        typo.prompt_line_height,
    );

    let routing_pill_rect = state.analysis().routing.as_ref().map(|pill| {
        let pill_w = u16::try_from(pill.label.chars().count())
            .map_or(220.0, |c| f32::from(c) * 7.2 + 18.0)
            .min(meta_rect.width * 0.5);
        RectPx::new(
            meta_rect.x + meta_rect.width - pill_w,
            meta_rect.y - 1.0,
            pill_w,
            typo.metadata_line_height + 4.0,
        )
    });

    let lens_rect = state.argument_lens().map(|lens| {
        let col = byte_offset_to_chars(state.prompt_text(), lens.anchor_byte);
        let col_f = u16::try_from(col).map_or(0.0, f32::from);
        let lens_w = 380.0_f32.min(dock_rect.width - 24.0);
        let rows_f = u16::try_from(lens.entries.len().max(1)).map_or(1.0, f32::from);
        let lens_h = rows_f * typo.output_line_height + 18.0;
        let max_x = dock_rect.x + dock_rect.width - lens_w;
        let lens_x = (input_rect.x + col_f * typo.prompt_advance()).clamp(dock_rect.x, max_x);
        let lens_y = (dock_rect.y - lens_h - 6.0).max(OUTER_PAD_PX);
        RectPx::new(lens_x, lens_y, lens_w, lens_h)
    });

    let (history_overlay_rect, history_item_rects) = layout_history_overlay(state, dock_rect);
    let danger_underlines = state
        .analysis()
        .risk
        .danger_ranges
        .iter()
        .map(|range| range_to_underline(state.prompt_text(), range, input_rect, typo))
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
    let typo = *state.typography();
    let row_count = state.search_results().len().clamp(1, 5);
    let row_h = typo.output_line_height + 6.0;
    let header_h = typo.metadata_line_height + 10.0;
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
fn range_to_underline(
    text: &str,
    range: &Range<usize>,
    input_rect: RectPx,
    typo: Typography,
) -> RectPx {
    let start_chars = byte_offset_to_chars(text, range.start);
    let end_chars = byte_offset_to_chars(text, range.end);
    let start_f = u16::try_from(start_chars).map_or(0.0, f32::from);
    let len_f = u16::try_from(end_chars.saturating_sub(start_chars).max(1)).map_or(1.0, f32::from);
    let x = input_rect.x + (start_f + 2.0) * typo.prompt_advance();
    RectPx::new(
        x,
        input_rect.y + typo.prompt_line_height - 2.0,
        len_f * typo.prompt_advance(),
        2.0,
    )
}

/// Counts `UTF-8` characters up to `byte_offset`.
fn byte_offset_to_chars(text: &str, byte_offset: usize) -> usize {
    let clamped = byte_offset.min(text.len());
    text.get(..clamped).map_or(0, |slice| slice.chars().count())
}

/// Estimates card height and whether output exceeds the inline preview limit.
fn estimate_block_height(block: &CommandBlock, body_w: f32, typo: Typography) -> (f32, bool) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let cols = (body_w / typo.output_advance()).floor().max(24.0) as usize;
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
    let height = CARD_HEADER_HEIGHT + 8.0 + lines_f * typo.output_line_height + CARD_PAD_PX + 2.0;
    (height, exceeds_preview)
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{CockpitState, PROMPT_ACCENT_PX, RectPx, compute_layout, tab_close_rect};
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

    #[test]
    fn keeps_the_bar_compact_while_only_one_tab_is_open() -> Result<(), Box<dyn std::error::Error>>
    {
        let clock = Arc::new(FakeClock::new(1_000));
        let state = CockpitState::new(clock)?;

        let layout = compute_layout(&state, 1280.0, 800.0);
        assert_eq!(layout.top_bar.tab_strip.tabs.len(), 0);
        assert_eq!(layout.top_bar.tab_strip.new_tab_rect, None);
        Ok(())
    }

    #[test]
    fn lays_out_a_clickable_tab_strip_once_a_second_tab_opens()
    -> Result<(), Box<dyn std::error::Error>> {
        let clock = Arc::new(FakeClock::new(1_000));
        let mut state = CockpitState::new(clock)?;
        state.set_tabs(
            vec![
                String::from("PWSH"),
                String::from("WSL Ubuntu-24.04"),
                String::from("CMD"),
            ],
            1,
        );

        let layout = compute_layout(&state, 1280.0, 800.0);
        let strip = &layout.top_bar.tab_strip;
        assert_eq!(strip.tabs.len(), 3);
        assert!(strip.new_tab_rect.is_some(), "expected a `+` new-tab chip");

        // Chips keep their slot order, sit left of the window controls, and never overlap.
        let mut prev_right = layout.top_bar.logo_rect.x + layout.top_bar.logo_rect.width;
        for (slot, rect) in &strip.tabs {
            assert!(
                rect.x > prev_right,
                "tab {slot} must not overlap its neighbour"
            );
            assert!(rect.x + rect.width <= layout.top_bar.min_btn_rect.x);
            prev_right = rect.x + rect.width;
        }
        assert_eq!(
            strip.tabs[1].0, 1,
            "strip slots must stay in creation order"
        );

        // Backend pills are laid out after the strip, not underneath it.
        let strip_end = strip.new_tab_rect.map_or(prev_right, |r| r.x + r.width);
        for (_, pill) in &layout.top_bar.backend_pills {
            assert!(
                pill.x >= strip_end,
                "backend pills must start after the tab strip"
            );
        }
        Ok(())
    }

    #[test]
    fn keeps_the_bar_elements_left_of_the_status_readout() -> Result<(), Box<dyn std::error::Error>>
    {
        let clock = Arc::new(FakeClock::new(1_000));
        let mut state = CockpitState::new(clock)?;
        state.set_tabs((0..8).map(|i| format!("WSL Ubuntu-24.0{i}")).collect(), 3);

        let layout = compute_layout(&state, 1280.0, 800.0);
        // The status LED starts 244px left of the window-control limit.
        let status_left = layout.top_bar.min_btn_rect.x - 16.0 - 244.0;
        let strip = &layout.top_bar.tab_strip;
        assert_ne!(strip.tabs.len(), 0);
        for (_, chip) in &strip.tabs {
            assert!(
                chip.x + chip.width <= status_left,
                "tab chips must stop before the status band"
            );
        }
        assert!(strip.new_tab_rect.is_some(), "the `+` chip must survive");
        for (_, pill) in &layout.top_bar.backend_pills {
            assert!(
                pill.x + pill.width <= status_left,
                "backend pills must stop before the status band"
            );
        }
        Ok(())
    }

    #[test]
    fn windows_the_strip_around_the_focused_tab_once_it_overflows()
    -> Result<(), Box<dyn std::error::Error>> {
        let clock = Arc::new(FakeClock::new(1_000));
        let mut state = CockpitState::new(clock)?;
        let titles: Vec<String> = (0..20).map(|i| format!("WSL Ubuntu-24.0{i}")).collect();
        state.set_tabs(titles, 17);

        let layout = compute_layout(&state, 1280.0, 800.0);
        let strip = &layout.top_bar.tab_strip;
        let visible: Vec<usize> = strip.tabs.iter().map(|(slot, _)| *slot).collect();
        assert!(visible.len() < 20, "an overflowing strip must window");
        assert!(
            visible.contains(&17),
            "the focused tab must never be one of the hidden ones"
        );
        assert_eq!(
            strip.hidden_leading + strip.hidden_trailing + visible.len(),
            20,
            "every tab is either visible or counted as hidden"
        );
        assert!(strip.new_tab_rect.is_some(), "the `+` chip must survive");

        // Chips stay in slot order, never overlap, and lead up to the `+` chip.
        let mut prev_right = 0.0;
        for (slot, rect) in &strip.tabs {
            assert!(rect.x >= prev_right, "tab {slot} must not overlap");
            prev_right = rect.x + rect.width;
        }
        let new_tab = strip.new_tab_rect.ok_or("expected a `+` chip")?;
        assert!(new_tab.x >= prev_right);
        Ok(())
    }

    #[test]
    fn pins_the_tab_close_zone_to_the_chips_right_edge() {
        let chip = RectPx::new(100.0, 7.0, 56.0, 24.0);
        let close = tab_close_rect(chip);
        assert_eq!(close.x + close.width, chip.x + chip.width);
        assert_eq!(close.y, chip.y);
        assert_eq!(close.height, chip.height);
        assert!(
            close.width < chip.width,
            "the close zone cannot own the chip"
        );
    }
}
