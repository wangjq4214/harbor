//! Widget-owned glyph atlas and GPU texture resources.

use crate::signal::RuntimeId;
use harbor_text::{
    AtlasGlyph, FontBook, FontSize, FontStyle, GlyphAtlas, GlyphKey, GlyphResolution,
    RasterizeResult,
};
use hashbrown::{HashMap, HashSet};

/// Glyph atlas shared by Widget runtimes on the UI/render thread.
///
/// The texture and bind group are recreated when the backing atlas grows. The
/// revision changes whenever growth or a repack invalidates previously issued UVs.
pub struct WidgetTextAtlas {
    device: wgpu::Device,
    fonts: FontBook,
    atlas: GlyphAtlas,
    texture: wgpu::Texture,
    sampler: wgpu::Sampler,
    bind_group_layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    texture_side: u32,
    active_glyphs: HashMap<RuntimeId, HashSet<GlyphKey>>,
    revision: u64,
    measured_advances: HashMap<GlyphKey, f32>,
}

impl WidgetTextAtlas {
    /// Creates an empty Widget atlas and its dynamic power-of-two GPU texture.
    pub fn new(device: &wgpu::Device, _queue: &wgpu::Queue, fonts: FontBook) -> Self {
        let atlas = GlyphAtlas::new();
        let texture_side = atlas.side();
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("widget glyph atlas bind group layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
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
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("widget glyph atlas sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        // The CPU atlas is empty; wgpu already guarantees zeroed texels.
        let (texture, bind_group) =
            create_texture_and_bind_group(device, &bind_group_layout, &sampler, texture_side);

        Self {
            device: device.clone(),
            fonts,
            atlas,
            texture,
            sampler,
            bind_group_layout,
            bind_group,
            texture_side,
            active_glyphs: HashMap::new(),
            revision: 0,
            measured_advances: HashMap::new(),
        }
    }

    /// Uses exactly the raster advance used by TextRunCache at this scale.
    pub(crate) fn advance_width(&mut self, ch: char, scale: f32, fallback: f32) -> f32 {
        let size = self.raster_size(scale);
        let GlyphResolution::Available(key) =
            self.fonts.resolve(ch, size.get(), FontStyle::REGULAR)
        else {
            return fallback;
        };
        if self.measured_advances.len() > 4096 {
            self.measured_advances.clear();
        }
        let physical = *self
            .measured_advances
            .entry(key)
            .or_insert_with(|| self.fonts.rasterize_from_key(key).0.advance_width);
        physical / scale
    }

    /// Ensures scene text at each local font scale times display DPI. Retains all
    /// sizes together before rasterizing any group, including across runtimes.
    pub(crate) fn ensure_scene_text<'a>(
        &mut self,
        owner: RuntimeId,
        texts: impl IntoIterator<Item = (&'a str, f32)>,
        scale_factor: f32,
        queue: &wgpu::Queue,
    ) -> u64 {
        let mut groups = std::collections::BTreeMap::<FontSize, Vec<&str>>::new();
        for (text, text_scale) in texts {
            groups
                .entry(self.raster_size(scale_factor * text_scale))
                .or_default()
                .push(text);
        }
        let groups: Vec<_> = groups
            .into_iter()
            .map(|(size, texts)| (size, collect_unique_chars(texts)))
            .collect();
        let mut active = HashSet::new();
        for (size, chars) in &groups {
            for ch in chars {
                if let GlyphResolution::Available(key) =
                    self.fonts.resolve(*ch, size.get(), FontStyle::REGULAR)
                {
                    active.insert(key);
                }
            }
        }
        self.active_glyphs.insert(owner, active);
        let retained_keys: Vec<GlyphKey> = self
            .active_glyphs
            .values()
            .flat_map(|keys| keys.iter().copied())
            .collect();
        for (size, chars) in groups {
            let result = self.atlas.rasterize_new_at_size_retaining(
                &self.fonts,
                &chars,
                size,
                &retained_keys,
            );
            match upload_kind(&result) {
                AtlasUploadKind::None => {}
                AtlasUploadKind::Incremental => self.upload_tiles(queue, &result.uploads),
                AtlasUploadKind::Full => {
                    let side = self.atlas.side();
                    if result.grew_from.is_some() {
                        self.grow_texture(queue, side);
                    } else {
                        let (texture, bind_group) = create_texture_and_bind_group(
                            &self.device,
                            &self.bind_group_layout,
                            &self.sampler,
                            side,
                        );
                        self.texture = texture;
                        self.bind_group = bind_group;
                        self.texture_side = side;
                    }
                    self.upload_tiles(queue, &result.uploads);
                    self.revision = self
                        .revision
                        .checked_add(1)
                        .expect("widget glyph atlas revision overflow");
                }
            }
        }
        self.revision
    }

    pub fn release_owner(&mut self, owner: RuntimeId) {
        self.active_glyphs.remove(&owner);
    }

    pub fn glyph(&self, ch: char, scale_factor: f32) -> Option<&AtlasGlyph> {
        self.atlas
            .glyph_by_char_at_size(ch, self.raster_size(scale_factor))
    }

    fn raster_size(&self, scale_factor: f32) -> FontSize {
        FontSize::new(self.fonts.size() * scale_factor).unwrap_or_else(|| {
            FontSize::new(self.fonts.size()).expect("configured font size is valid")
        })
    }

    pub fn bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.bind_group_layout
    }

    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    #[cfg(test)]
    pub(crate) fn texture_side(&self) -> u32 {
        self.texture_side
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// Replaces the backing `FontBook`, clears cached glyphs/advances, allocates a
    /// fresh atlas texture/bind group, and bumps the revision so all runtimes rebind.
    pub(crate) fn replace_fonts(&mut self, fonts: FontBook) {
        self.fonts = fonts;
        self.atlas = GlyphAtlas::new();
        self.texture_side = self.atlas.side();
        self.active_glyphs.clear();
        self.measured_advances.clear();
        let (texture, bind_group) = create_texture_and_bind_group(
            &self.device,
            &self.bind_group_layout,
            &self.sampler,
            self.texture_side,
        );
        self.texture = texture;
        self.bind_group = bind_group;
        self.revision = self.revision.wrapping_add(1);
    }

    fn grow_texture(&mut self, queue: &wgpu::Queue, new_side: u32) {
        if self.texture_side >= new_side {
            return;
        }
        let old_side = self.texture_side;
        let (new_texture, new_bind_group) = create_texture_and_bind_group(
            &self.device,
            &self.bind_group_layout,
            &self.sampler,
            new_side,
        );
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("widget glyph atlas gpu grow copy"),
            });
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &new_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: old_side,
                height: old_side,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        self.texture = new_texture;
        self.bind_group = new_bind_group;
        self.texture_side = new_side;
    }

    fn upload_tiles(&self, queue: &wgpu::Queue, uploads: &[harbor_text::GlyphUpload]) {
        for glyph in uploads {
            if glyph.width == 0 || glyph.height == 0 {
                continue;
            }
            let padded_bytes_per_row = glyph.width.div_ceil(256) * 256;
            let mut tile_data = vec![0u8; (padded_bytes_per_row * glyph.height) as usize];
            let width = glyph.width as usize;
            for row in 0..glyph.height as usize {
                let src_offset = row * width;
                let dst_offset = row * padded_bytes_per_row as usize;
                tile_data[dst_offset..dst_offset + width]
                    .copy_from_slice(&glyph.pixels[src_offset..src_offset + width]);
            }

            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: glyph.atlas_x,
                        y: glyph.atlas_y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &tile_data,
                wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(glyph.height),
                    offset: 0,
                },
                wgpu::Extent3d {
                    width: glyph.width,
                    height: glyph.height,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
}

fn create_texture_and_bind_group(
    device: &wgpu::Device,
    bind_group_layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    side: u32,
) -> (wgpu::Texture, wgpu::BindGroup) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("widget glyph atlas texture"),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("widget glyph atlas bind group"),
        layout: bind_group_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    (texture, bind_group)
}

fn collect_unique_chars<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<char> {
    let mut chars: Vec<char> = texts.into_iter().flat_map(str::chars).collect();
    chars.sort_unstable();
    chars.dedup();
    chars
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AtlasUploadKind {
    None,
    Incremental,
    Full,
}

fn upload_kind(result: &RasterizeResult) -> AtlasUploadKind {
    if result.new_keys.is_empty() {
        AtlasUploadKind::None
    } else if result.evicted {
        AtlasUploadKind::Full
    } else {
        AtlasUploadKind::Incremental
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_text_collection_deduplicates_and_keeps_spaces() {
        assert_eq!(
            collect_unique_chars(["B A", "AB", "中中"]),
            vec![' ', 'A', 'B', '中']
        );
    }

    #[test]
    fn upload_kind_distinguishes_noop_incremental_and_repack() {
        assert_eq!(
            upload_kind(&RasterizeResult {
                new_keys: Vec::new(),
                evicted: false,
                grew_from: None,
                uploads: Vec::new(),
            }),
            AtlasUploadKind::None
        );
        let key = GlyphKey::new(
            harbor_text::FaceId::PRIMARY,
            harbor_text::GlyphId::new(1),
            harbor_text::FontSize::new(12.0).unwrap(),
            harbor_text::FontStyle::REGULAR,
        );
        assert_eq!(
            upload_kind(&RasterizeResult {
                new_keys: vec![key],
                evicted: false,
                grew_from: None,
                uploads: Vec::new(),
            }),
            AtlasUploadKind::Incremental
        );
        assert_eq!(
            upload_kind(&RasterizeResult {
                new_keys: vec![key],
                evicted: true,
                grew_from: None,
                uploads: Vec::new(),
            }),
            AtlasUploadKind::Full
        );
    }
}
