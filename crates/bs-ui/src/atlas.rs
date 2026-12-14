//! @file `atlas.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Shelf-packed `Rgba8Unorm` `cosmic-text` glyph atlas on the GPU.
//!
//! @since 13/12/2026
//! @updated 14/12/2026
// ---------- IMPORTS
use std::collections::HashMap;

use cosmic_text::{CacheKey, FontSystem, SwashCache, SwashContent};

// ---------- CONSTANTS
/// Square dimension of the `cosmic-text` GPU glyph atlas texture.
const ATLAS_SIZE: u32 = 2048;

// ---------- TYPES
/// Cached glyph placement and UV coordinates inside [`GlyphAtlas`].
#[derive(Clone, Copy, Debug)]
pub struct CachedGlyph {
    /// Normalized `[u0, v0, u1, v1]` texture coordinates.
    pub uv_rect: [f32; 4],
    /// Horizontal bearing offset in pixels.
    pub left: i32,
    /// Vertical bearing offset in pixels.
    pub top: i32,
    /// Glyph bitmap width in pixels.
    pub width: u32,
    /// Glyph bitmap height in pixels.
    pub height: u32,
    /// `true` when rasterized as full RGBA emoji rather than alpha mask.
    pub is_color: bool,
}

/// Rasterizer state passed when uploading missing glyphs into [`GlyphAtlas`].
pub struct AtlasUploadCtx<'a> {
    /// Active `cosmic-text` font database.
    pub font_system: &'a mut FontSystem,
    /// Active glyph rasterizer cache.
    pub swash_cache: &'a mut SwashCache,
    /// GPU transfer queue.
    pub queue: &'a wgpu::Queue,
}

/// Shelf-packed `Rgba8Unorm` glyph atlas stored on the GPU.
pub struct GlyphAtlas {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    cursor_x: u32,
    cursor_y: u32,
    row_height: u32,
    entries: HashMap<CacheKey, CachedGlyph>,
}

// ---------- METHODS
impl GlyphAtlas {
    /// Allocates the `2048x2048` atlas texture and sampler bind group.
    #[must_use]
    pub fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bs-glyph-atlas"),
            size: wgpu::Extent3d {
                width: ATLAS_SIZE,
                height: ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("bs-glyph-sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bs-glyph-atlas-bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        Self {
            texture,
            bind_group,
            cursor_x: 1,
            cursor_y: 1,
            row_height: 0,
            entries: HashMap::new(),
        }
    }

    /// Returns the bind group referencing the atlas texture and sampler.
    #[must_use]
    pub const fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    /// Retrieves or rasterizes and uploads a glyph by `cache_key`.
    pub fn get_or_upload(
        &mut self,
        ctx: &mut AtlasUploadCtx<'_>,
        cache_key: CacheKey,
    ) -> Option<CachedGlyph> {
        if let Some(cached) = self.entries.get(&cache_key) {
            return Some(*cached);
        }

        let image = ctx
            .swash_cache
            .get_image(ctx.font_system, cache_key)
            .as_ref()?;
        let w = image.placement.width;
        let h = image.placement.height;
        if w == 0 || h == 0 {
            return None;
        }

        if self.cursor_x + w + 1 >= ATLAS_SIZE {
            self.cursor_x = 1;
            self.cursor_y += self.row_height + 1;
            self.row_height = 0;
        }
        if self.cursor_y + h + 1 >= ATLAS_SIZE {
            // Reset shelf cursor and clear stale cache entries when the atlas fills up.
            self.cursor_x = 1;
            self.cursor_y = 1;
            self.row_height = 0;
            self.entries.clear();
        }

        let is_color = matches!(image.content, SwashContent::Color);
        let rgba_bytes = raster_to_rgba(image.content, &image.data);

        ctx.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: self.cursor_x,
                    y: self.cursor_y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &rgba_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * w),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );

        let atlas_f = to_f32_clamped(ATLAS_SIZE);
        let uv_rect = [
            to_f32_clamped(self.cursor_x) / atlas_f,
            to_f32_clamped(self.cursor_y) / atlas_f,
            to_f32_clamped(self.cursor_x + w) / atlas_f,
            to_f32_clamped(self.cursor_y + h) / atlas_f,
        ];

        self.cursor_x += w + 1;
        self.row_height = self.row_height.max(h);

        let cached = CachedGlyph {
            uv_rect,
            left: image.placement.left,
            top: image.placement.top,
            width: w,
            height: h,
            is_color,
        };
        self.entries.insert(cache_key, cached);
        Some(cached)
    }
}

// ---------- FUNCTIONS
/// Lossless `u32 -> f32` conversion clamped to `u16::MAX`.
#[must_use]
pub fn to_f32_clamped(px: u32) -> f32 {
    u16::try_from(px).map_or(f32::from(u16::MAX), f32::from)
}

/// Converts `swash` raster formats into `Rgba8Unorm` bytes for the GPU atlas.
fn raster_to_rgba(content: SwashContent, data: &[u8]) -> Vec<u8> {
    match content {
        SwashContent::Color => data.to_vec(),
        SwashContent::Mask => data.iter().flat_map(|&a| [255, 255, 255, a]).collect(),
        SwashContent::SubpixelMask => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|rgb| {
                let alpha = rgb.iter().copied().max().unwrap_or(0);
                [255, 255, 255, alpha]
            })
            .collect(),
    }
}
