//! @file `mod.rs`
//!
//! @version 0.3.1
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary `wgpu` + `cosmic-text` GPU cockpit renderer orchestrating scene composition and passes.
//!
//! @since 14/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use std::sync::Arc;

use winit::window::Window;

use crate::error::UiError;
use crate::layout::CockpitLayout;
use crate::state::CockpitState;
use crate::text::TextEngine;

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
    pub fn new(window: Arc<Window>) -> Result<Self, UiError> {
        #[allow(clippy::cast_possible_truncation)]
        let scale_factor = (window.scale_factor() as f32).clamp(0.5, 4.0);
        let gpu = GpuContext::new(window)?;
        let text = TextEngine::new(gpu.device(), gpu.atlas_bgl());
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
