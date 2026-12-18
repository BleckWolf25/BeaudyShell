//! @file `mod.rs`
//!
//! @version 0.3.2
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary `wgpu` + `cosmic-text` GPU cockpit renderer orchestrating scene composition and hit-testing.
//!
//! @since 14/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use std::sync::Arc;

use bs_core::CommandBlock;
use winit::window::Window;

use crate::error::UiError;
use crate::layout::{BlockLayout, CockpitLayout, PromptLayout};
use crate::state::CockpitState;
use crate::text::{TextBoxSpec, TextEngine};

mod draw;
mod gpu;

use self::draw::{SceneParams, build_scene};
use self::gpu::GpuContext;

// ---------- TYPES
/// High-performance `wgpu` + `cosmic-text` renderer with hardware scissor clipping and `HiDPI`.
pub struct WgpuRenderer {
    gpu: GpuContext,
    text: TextEngine,
    scale_factor: f32,
}

// ---------- METHODS
impl WgpuRenderer {
    /// Initializes `wgpu` surface, render pipelines, and `cosmic-text` font shaping state.
    ///
    /// # Errors
    /// Returns [`UiError::Gpu`] if no compatible GPU adapter or device is available.
    pub fn new(window: Arc<Window>, preferred_font_family: Option<&str>) -> Result<Self, UiError> {
        #[allow(clippy::cast_possible_truncation)]
        let scale_factor = (window.scale_factor() as f32).clamp(0.5, 4.0);
        let gpu = GpuContext::new(window)?;
        let text = TextEngine::new(gpu.device(), gpu.atlas_bgl(), preferred_font_family);
        Ok(Self {
            gpu,
            text,
            scale_factor,
        })
    }

    /// Updates physical surface dimensions and `HiDPI` scale factor.
    pub fn resize(&mut self, width: u32, height: u32, scale_factor: f64) {
        #[allow(clippy::cast_possible_truncation)]
        let clamped_scale = (scale_factor as f32).clamp(0.5, 4.0);
        self.scale_factor = clamped_scale;
        self.gpu.resize(width, height);
    }

    /// Hit-tests logical pointer X coordinate against the scrolled prompt input line.
    pub fn hit_test_prompt(
        &mut self,
        state: &CockpitState,
        p_layout: &PromptLayout,
        pointer_x: f32,
    ) -> usize {
        let prompt = state.prompt_text();
        let clamped = state.cursor_byte().min(prompt.len());
        let typo = state.typography();
        let prefix = format!("$ {}", prompt.get(..clamped).unwrap_or(""));
        let caret_rel =
            self.text
                .measure_width(&prefix, typo.prompt_font_size, typo.prompt_line_height);
        let max_visible_w = (p_layout.input_rect.width - 12.0).max(40.0);
        let h_scroll = (caret_rel - max_visible_w).max(0.0);

        let full = format!("$ {prompt}");
        let spec = TextBoxSpec {
            origin: (p_layout.input_rect.x - h_scroll, p_layout.input_rect.y),
            bounds: (
                p_layout.input_rect.width + h_scroll + 32.0,
                typo.prompt_line_height * 1.5,
            ),
            font_size: typo.prompt_font_size,
            line_height: typo.prompt_line_height,
        };
        let byte_in_full =
            self.text
                .hit_test_text(&full, spec, (pointer_x, p_layout.input_rect.y + 4.0));
        byte_in_full.saturating_sub(2).min(prompt.len())
    }

    /// Hit-tests logical pointer `(x, y)` against a block card's wrapped `output` text.
    #[must_use = "use returned byte offset for block text selection"]
    pub fn hit_test_block_output(
        &mut self,
        block: &CommandBlock,
        layout: &BlockLayout,
        pos: (f32, f32),
    ) -> Option<usize> {
        if block.output.is_empty() {
            return None;
        }
        let typo = layout.typography;
        let out_y = layout.body_rect.y + typo.output_line_height + 2.0;
        let out_h = (layout.card_rect.y + layout.card_rect.height - out_y - 8.0).max(0.0);
        if out_h < typo.output_line_height {
            return None;
        }
        let spec = TextBoxSpec {
            origin: (layout.body_rect.x, out_y),
            bounds: (layout.body_rect.width, out_h),
            font_size: typo.output_font_size,
            line_height: typo.output_line_height,
        };
        Some(self.text.hit_test_text(&block.output, spec, pos))
    }

    /// Renders one complete frame of window bar, blocks, telemetry dock, prompt, and overlays.
    ///
    /// # Errors
    /// Returns [`UiError::Gpu`] if acquiring or presenting the swapchain texture fails.
    pub fn render(
        &mut self,
        state: &CockpitState,
        layout: &CockpitLayout,
        hover_pos: (f32, f32),
    ) -> Result<(), UiError> {
        let params = SceneParams {
            queue: self.gpu.queue(),
            scale: self.scale_factor,
            hover_pos,
        };
        let scene = build_scene(state, layout, &mut self.text, &params);
        self.gpu.submit_frame(self.text.atlas_bind_group(), &scene)
    }
}
