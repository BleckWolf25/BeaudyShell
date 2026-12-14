//! @file `gpu.rs`
//!
//! @version 0.1.1
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary `wgpu` surface, instanced pipelines, and scissored multi-batch frame submission.
//!
//! @since 14/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use std::ops::Range;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;
use winit::window::Window;

use crate::atlas::to_f32_clamped;
use crate::error::UiError;
use crate::shaders::{RECT_WGSL, TEXT_WGSL};
use crate::text::GlyphInstance;
use crate::theme::VOID;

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
/// Viewport uniform payload uploaded each resize.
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

/// Per-instance solid rectangle descriptor in physical pixels.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct RectInstance {
    /// Physical `[x, y, width, height]`.
    pub rect: [f32; 4],
    /// Linear `RGBA` fill color.
    pub color: [f32; 4],
}

/// Scissored draw slice referencing contiguous rect and glyph ranges.
#[derive(Clone, Debug)]
pub struct DrawBatch {
    /// Optional physical pixel scissor `[x, y, width, height]`.
    pub scissor: Option<[u32; 4]>,
    /// Instance range inside `SceneFrame::rects`.
    pub rect_range: Range<u32>,
    /// Instance range inside `SceneFrame::glyphs`.
    pub glyph_range: Range<u32>,
}

/// Complete CPU-assembled frame buffers submitted to [`GpuContext::submit_frame`].
pub struct SceneFrame {
    /// All rectangle instances across batches.
    pub rects: Vec<RectInstance>,
    /// All glyph instances across batches.
    pub glyphs: Vec<GlyphInstance>,
    /// Ordered scissored draw batches.
    pub batches: Vec<DrawBatch>,
}

/// Initialized `wgpu` surface, adapter, device, and queue bundle.
struct GpuInit {
    surface: wgpu::Surface<'static>,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

/// Low-level `wgpu` device, swapchain surface, pipelines, and dynamic instance buffers.
pub struct GpuContext {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    viewport_buf: wgpu::Buffer,
    viewport_bind_group: wgpu::BindGroup,
    atlas_bgl: wgpu::BindGroupLayout,
    corner_buf: wgpu::Buffer,
    rect_pipeline: wgpu::RenderPipeline,
    text_pipeline: wgpu::RenderPipeline,
    rect_instance_buf: wgpu::Buffer,
    rect_instance_cap: usize,
    glyph_instance_buf: wgpu::Buffer,
    glyph_instance_cap: usize,
}

// ---------- METHODS
impl GpuContext {
    /// Creates the `wgpu` surface, device, pipelines, and initial instance buffers.
    ///
    /// # Errors
    /// Returns [`UiError::Gpu`] if adapter/device creation or surface config fails.
    pub fn new(window: Arc<Window>) -> Result<Self, UiError> {
        let size = window.inner_size();
        let init = init_surface_and_device(window)?;
        let config = configure_surface(
            &init.surface,
            &init.adapter,
            &init.device,
            (size.width, size.height),
        )?;

        let (viewport_buf, viewport_bgl, viewport_bind_group) =
            create_viewport_resources(&init.device, config.width, config.height);
        let atlas_bgl = create_atlas_bind_group_layout(&init.device);

        let corners: Vec<CornerVertex> = UNIT_QUAD_CORNERS
            .iter()
            .map(|c| CornerVertex { corner: *c })
            .collect();
        let corner_buf = init
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("bs-corner-vbo"),
                contents: bytemuck::cast_slice(&corners),
                usage: wgpu::BufferUsages::VERTEX,
            });

        let rect_pipeline = create_rect_pipeline(&init.device, &viewport_bgl, config.format);
        let text_pipeline =
            create_text_pipeline(&init.device, &viewport_bgl, &atlas_bgl, config.format);

        let rect_instance_buf = create_instance_buffer::<RectInstance>(
            &init.device,
            "bs-rect-instances",
            INITIAL_INSTANCE_CAP,
        );
        let glyph_instance_buf = create_instance_buffer::<GlyphInstance>(
            &init.device,
            "bs-glyph-instances",
            INITIAL_INSTANCE_CAP,
        );

        Ok(Self {
            surface: init.surface,
            device: init.device,
            queue: init.queue,
            config,
            viewport_buf,
            viewport_bind_group,
            atlas_bgl,
            corner_buf,
            rect_pipeline,
            text_pipeline,
            rect_instance_buf,
            rect_instance_cap: INITIAL_INSTANCE_CAP,
            glyph_instance_buf,
            glyph_instance_cap: INITIAL_INSTANCE_CAP,
        })
    }

    /// Returns the `wgpu` device handle.
    #[must_use]
    pub const fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Returns the `wgpu` queue handle.
    #[must_use]
    pub const fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Returns the glyph atlas bind group layout.
    #[must_use]
    pub const fn atlas_bgl(&self) -> &wgpu::BindGroupLayout {
        &self.atlas_bgl
    }

    /// Reconfigures swapchain surface and viewport uniform on window resize.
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

    /// Uploads instance buffers and executes scissored render batches in one render pass.
    ///
    /// # Errors
    /// Returns [`UiError::Gpu`] if the swapchain surface enters a validation error state.
    pub fn submit_frame(
        &mut self,
        atlas_bg: &wgpu::BindGroup,
        scene: &SceneFrame,
    ) -> Result<(), UiError> {
        self.upload_instances(&scene.rects, &scene.glyphs);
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

            self.record_batches(&mut pass, atlas_bg, &scene.batches);
        }

        self.queue.submit(Some(encoder.finish()));
        self.queue.present(frame);
        Ok(())
    }

    /// Grows GPU instance buffers when needed and uploads frame slices.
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

    /// Dispatches scissored rect and glyph draw calls inside the active render pass.
    fn record_batches<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        atlas_bg: &'a wgpu::BindGroup,
        batches: &[DrawBatch],
    ) {
        let target_w = self.config.width;
        let target_h = self.config.height;

        for batch in batches {
            let [sx, sy, sw, sh] = match batch.scissor {
                Some(raw) => clamp_scissor(raw, target_w, target_h),
                None => [0, 0, target_w, target_h],
            };
            if sw == 0 || sh == 0 {
                continue;
            }
            pass.set_scissor_rect(sx, sy, sw, sh);

            if !batch.rect_range.is_empty() {
                pass.set_pipeline(&self.rect_pipeline);
                pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                pass.set_vertex_buffer(0, self.corner_buf.slice(..));
                pass.set_vertex_buffer(1, self.rect_instance_buf.slice(..));
                pass.draw(0..6, batch.rect_range.clone());
            }

            if !batch.glyph_range.is_empty() {
                pass.set_pipeline(&self.text_pipeline);
                pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                pass.set_bind_group(1, atlas_bg, &[]);
                pass.set_vertex_buffer(0, self.corner_buf.slice(..));
                pass.set_vertex_buffer(1, self.glyph_instance_buf.slice(..));
                pass.draw(0..6, batch.glyph_range.clone());
            }
        }
    }
}

// ---------- FUNCTIONS
/// Initializes `wgpu`, preferring `DX12` on Windows so third-party Vulkan layers are not probed.
fn init_surface_and_device(window: Arc<Window>) -> Result<GpuInit, UiError> {
    if cfg!(windows) && std::env::var_os("WGPU_BACKEND").is_none() {
        let mut dx12_desc = wgpu::InstanceDescriptor::new_without_display_handle();
        dx12_desc.backends = wgpu::Backends::DX12;
        if let Ok(init) = try_init_with_descriptor(window.clone(), dx12_desc) {
            return Ok(init);
        }
    }
    try_init_with_descriptor(
        window,
        wgpu::InstanceDescriptor::new_without_display_handle(),
    )
}

/// Attempts surface, adapter, and logical device creation with `desc`.
fn try_init_with_descriptor(
    window: Arc<Window>,
    desc: wgpu::InstanceDescriptor,
) -> Result<GpuInit, UiError> {
    let instance = wgpu::Instance::new(desc);
    let surface = instance
        .create_surface(window)
        .map_err(|err| UiError::Gpu {
            reason: err.to_string(),
        })?;
    let (adapter, device, queue) = request_gpu(&instance, &surface)?;
    Ok(GpuInit {
        surface,
        adapter,
        device,
        queue,
    })
}

/// Clamps a physical scissor box safely inside `[0..target_w, 0..target_h]`.
fn clamp_scissor(raw: [u32; 4], target_w: u32, target_h: u32) -> [u32; 4] {
    let x = raw[0].min(target_w);
    let y = raw[1].min(target_h);
    let w = raw[2].min(target_w.saturating_sub(x));
    let h = raw[3].min(target_h.saturating_sub(y));
    [x, y, w, h]
}

/// Requests the GPU adapter and logical device for a surface.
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
