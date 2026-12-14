//! @file `theme.rs`
//!
//! @version 0.2.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Tactile Hardware Console color tokens, `ANSI` palette, and typography constants.
//!
//! @since 13/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use bs_core::{AnsiColor, BackendTarget, CommandStatus};
use bs_intellisense::{RiskLevel, TokenKind, TokenWarning};

// ---------- CONSTANTS
/// Primary GPU canvas background (`#0D0F12`).
pub const VOID: ColorRgba = ColorRgba::rgb(0x0D, 0x0F, 0x12);

/// Active Command Block card and prompt dock surface (`#15181E`).
pub const SURFACE: ColorRgba = ColorRgba::rgb(0x15, 0x18, 0x1E);

/// Slightly raised header bar strip inside cards and top bar (`#191D25`).
pub const HEADER_STRIP: ColorRgba = ColorRgba::rgb(0x19, 0x1D, 0x25);

/// Hover states, inline flag lens, and pinned watcher dock (`#1E222B`).
pub const ELEVATED: ColorRgba = ColorRgba::rgb(0x1E, 0x22, 0x2B);

/// `1px` crisp hairline dividers between atomic blocks (`#2A2F3A`).
pub const BORDER: ColorRgba = ColorRgba::rgb(0x2A, 0x2F, 0x3A);

/// Primary command text and standard `stdout` (`#ECEFF4`).
pub const INK_PRIMARY: ColorRgba = ColorRgba::rgb(0xEC, 0xEF, 0xF4);

/// Ghost autocompletions, timestamps, and secondary metadata (`#7B8496`).
pub const INK_MUTED: ColorRgba = ColorRgba::rgb(0x7B, 0x84, 0x96);

/// Exit code `0`, valid binary path, active `WSL`/Linux backend badge (`#34D399`).
pub const PHOSPHOR: ColorRgba = ColorRgba::rgb(0x34, 0xD3, 0x99);

/// Windows native backend badge (`pwsh` / `cmd`), active cursor & focus (`#60A5FA`).
pub const COBALT: ColorRgba = ColorRgba::rgb(0x60, 0xA5, 0xFA);

/// Missing file path warning, non-zero non-fatal exit, path translation pill (`#F59E0B`).
pub const AMBER: ColorRgba = ColorRgba::rgb(0xF5, 0x9E, 0x0B);

/// Destructive command guard and fatal `stderr` badge (`#F43F5E`).
pub const CRIMSON: ColorRgba = ColorRgba::rgb(0xF4, 0x3F, 0x5E);

/// Scrollbar track fill (`#111419`).
pub const SCROLLBAR_TRACK: ColorRgba = ColorRgba::rgb(0x11, 0x14, 0x19);

/// Scrollbar thumb fill (`#3B4354`).
pub const SCROLLBAR_THUMB: ColorRgba = ColorRgba::rgb(0x3B, 0x43, 0x54);

/// Primary monospace font family preference.
pub const PRIMARY_FONT_FAMILY: &str = "JetBrains Mono";

/// Active prompt input font size in logical pixels (`design.md` section 2).
pub const PROMPT_FONT_SIZE: f32 = 14.0;

/// Active prompt line-height (`1.5x`).
pub const PROMPT_LINE_HEIGHT: f32 = 21.0;

/// Command block output font size in logical pixels.
pub const OUTPUT_FONT_SIZE: f32 = 13.0;

/// Command block output line-height.
pub const OUTPUT_LINE_HEIGHT: f32 = 19.0;

/// Block metadata header font size (`11px` uppercase tracked labels).
pub const METADATA_FONT_SIZE: f32 = 11.0;

/// Block metadata header line-height.
pub const METADATA_LINE_HEIGHT: f32 = 16.0;

/// Top cockpit bar height in logical pixels.
pub const TOP_BAR_HEIGHT: f32 = 38.0;

/// Width of the left backend/guardrail strip on the prompt cockpit (`2px`).
pub const PROMPT_ACCENT_PX: f32 = 2.0;

/// Width of the right-hand Telemetry Dock when pinned watchers exist.
pub const TELEMETRY_DOCK_WIDTH: f32 = 340.0;

/// Hairline border thickness (`1px`).
pub const HAIRLINE_PX: f32 = 1.0;

// ---------- TYPES
/// Calibrated `RGBA` color token with `sRGB`-to-linear conversion for `wgpu`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ColorRgba {
    /// Red channel (`0..=255`).
    pub r: u8,
    /// Green channel (`0..=255`).
    pub g: u8,
    /// Blue channel (`0..=255`).
    pub b: u8,
    /// Alpha channel (`0..=255`).
    pub a: u8,
}

// ---------- METHODS
impl ColorRgba {
    /// Constructs an opaque `sRGB` color token.
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// Returns a copy with overridden alpha byte.
    #[must_use]
    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    /// Converts `sRGB` channels to normalized linear `[f32; 4]` for `wgpu` `sRGB` targets.
    #[must_use]
    pub fn to_linear_f32(self) -> [f32; 4] {
        [
            srgb_channel_to_linear(self.r),
            srgb_channel_to_linear(self.g),
            srgb_channel_to_linear(self.b),
            f32::from(self.a) / 255.0,
        ]
    }

    /// Converts to `cosmic_text::Color`.
    #[must_use]
    pub const fn to_cosmic(self) -> cosmic_text::Color {
        cosmic_text::Color::rgba(self.r, self.g, self.b, self.a)
    }

    /// Computes relative luminance according to `WCAG 2.1`.
    #[must_use]
    pub fn relative_luminance(self) -> f32 {
        let lin = self.to_linear_f32();
        0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]
    }

    /// Computes `WCAG 2.1` contrast ratio against `other`.
    #[must_use]
    pub fn contrast_ratio(self, other: Self) -> f32 {
        let l1 = self.relative_luminance();
        let l2 = other.relative_luminance();
        let (bright, dark) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (bright + 0.05) / (dark + 0.05)
    }
}

// ---------- FUNCTIONS
/// Resolves the backend badge and accent strip color token.
#[must_use]
pub const fn backend_color(backend: &BackendTarget) -> ColorRgba {
    if backend.is_posix() { PHOSPHOR } else { COBALT }
}

/// Resolves the prompt's `2px` left accent strip color, shifting to [`CRIMSON`] on danger.
#[must_use]
pub const fn prompt_strip_color(backend: &BackendTarget, risk: RiskLevel) -> ColorRgba {
    if matches!(risk, RiskLevel::Destructive) {
        CRIMSON
    } else {
        backend_color(backend)
    }
}

/// Resolves the exit status badge color for a command block.
#[must_use]
pub const fn status_color(status: CommandStatus) -> ColorRgba {
    match status {
        CommandStatus::Running => COBALT,
        CommandStatus::Succeeded => PHOSPHOR,
        CommandStatus::Failed { exit_code } if exit_code == 1 || exit_code == 2 => AMBER,
        _ => CRIMSON,
    }
}

/// Resolves foreground text color for a `Tree-sitter` syntax span.
#[must_use]
pub const fn span_color(kind: TokenKind, warning: TokenWarning) -> ColorRgba {
    match warning {
        TokenWarning::Destructive => CRIMSON,
        TokenWarning::MissingPath => AMBER,
        _ => match kind {
            TokenKind::Command | TokenKind::Builtin => PHOSPHOR,
            TokenKind::Flag | TokenKind::Variable => COBALT,
            TokenKind::StringLiteral => AMBER,
            TokenKind::Pipe | TokenKind::Operator | TokenKind::Comment => INK_MUTED,
            TokenKind::Danger => CRIMSON,
            _ => INK_PRIMARY,
        },
    }
}

/// Maps 16-color `ANSI` `SGR` codes to harmonious Tactile Hardware Console colors.
#[must_use]
pub const fn ansi_color_to_rgba(color: AnsiColor) -> ColorRgba {
    match color {
        AnsiColor::Black => INK_MUTED,
        AnsiColor::Red | AnsiColor::BrightRed => CRIMSON,
        AnsiColor::Green | AnsiColor::BrightGreen => PHOSPHOR,
        AnsiColor::Yellow | AnsiColor::BrightYellow => AMBER,
        AnsiColor::Blue | AnsiColor::BrightBlue => COBALT,
        AnsiColor::Magenta | AnsiColor::BrightMagenta => ColorRgba::rgb(0xC0, 0x84, 0xFC),
        AnsiColor::Cyan | AnsiColor::BrightCyan => ColorRgba::rgb(0x38, 0xBD, 0xF8),
        AnsiColor::BrightBlack => ColorRgba::rgb(0x64, 0x6D, 0x7E),
        _ => INK_PRIMARY,
    }
}

/// Converts one 8-bit `sRGB` channel to linear `[0.0, 1.0]`.
fn srgb_channel_to_linear(channel: u8) -> f32 {
    let s = f32::from(channel) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{
        BackendTarget, COBALT, CRIMSON, INK_PRIMARY, RiskLevel, SURFACE, prompt_strip_color,
    };

    // HAPPY PATH
    #[test]
    fn primary_ink_on_surface_meets_wcag_aaa_contrast() {
        let ratio = INK_PRIMARY.contrast_ratio(SURFACE);
        assert!(ratio >= 7.0, "contrast ratio was {ratio}");
    }

    #[test]
    fn prompt_strip_turns_crimson_on_destructive_command() {
        assert_eq!(
            prompt_strip_color(&BackendTarget::Pwsh, RiskLevel::Destructive),
            CRIMSON
        );
        assert_eq!(
            prompt_strip_color(&BackendTarget::Pwsh, RiskLevel::Safe),
            COBALT
        );
    }
}
