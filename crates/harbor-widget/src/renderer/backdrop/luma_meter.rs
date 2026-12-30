use super::BYTES_PER_PIXEL;
use super::pyramid::{PyramidPool, mip_size_at};
use crate::scene::primitive::ScissorRect;
use hashbrown::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
use std::time::{Duration, Instant};

const LUMA_RING_SLOTS: usize = 8;
const LUMA_MIN_SLOT_BYTES: u64 = 4096;
const LUMA_READY_PENDING: u8 = 0;
const LUMA_READY_OK: u8 = 1;
const LUMA_READY_ERR: u8 = 2;
const LUMA_MIN_INTERVAL: Duration = Duration::from_millis(80);
const LUMA_BURST_ALLOW: u8 = 2;

enum LumaSlotState {
    Idle,
    Recorded {
        surface_id: u64,
        width: u32,
        height: u32,
        padded_bytes_per_row: u32,
        byte_len: u64,
    },
    Mapping {
        surface_id: u64,
        width: u32,
        height: u32,
        padded_bytes_per_row: u32,
        byte_len: u64,
        ready: Arc<AtomicU8>,
    },
}

struct LumaSlot {
    buffer: wgpu::Buffer,
    capacity: u64,
    state: LumaSlotState,
}

/// Ring-buffered non-blocking lowest-mip luminance readback helper owned by [`super::BackdropRenderer`].
///
/// Copies the projected footprint of eligible `Auto Tone` glass surfaces from the lowest
/// Mipmap pyramid level into `COPY_DST | MAP_READ` staging buffers, starts `map_async`
/// after queue submission, and polls completions with `wgpu::PollType::Poll` (never blocking).
pub(super) struct LumaMeter {
    is_bgra: bool,
    is_srgb: bool,
    slots: Vec<LumaSlot>,
    last_recorded: HashMap<u64, (Instant, u8)>,
}

impl LumaMeter {
    pub(super) fn new(format: wgpu::TextureFormat) -> Self {
        let is_bgra = matches!(
            format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        Self {
            is_bgra,
            is_srgb: format.is_srgb(),
            slots: Vec::new(),
            last_recorded: HashMap::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.slots.clear();
        self.last_recorded.clear();
    }
    pub(super) fn retain_ids(&mut self, live_ids: &hashbrown::HashSet<u64>) {
        self.last_recorded.retain(|id, _| live_ids.contains(id));
    }

    pub(super) fn has_pending(&self) -> bool {
        self.slots
            .iter()
            .any(|slot| !matches!(slot.state, LumaSlotState::Idle))
    }

    fn has_in_flight_for(&self, surface_id: u64) -> bool {
        self.slots.iter().any(|slot| match slot.state {
            LumaSlotState::Idle => false,
            LumaSlotState::Recorded { surface_id: id, .. }
            | LumaSlotState::Mapping { surface_id: id, .. } => id == surface_id,
        })
    }

    fn acquire_slot(&mut self, device: &wgpu::Device, needed_bytes: u64) -> Option<&mut LumaSlot> {
        let target_cap = needed_bytes.max(LUMA_MIN_SLOT_BYTES);
        if let Some(idx) = self
            .slots
            .iter()
            .position(|slot| matches!(slot.state, LumaSlotState::Idle))
        {
            if self.slots[idx].capacity < target_cap {
                self.slots[idx].buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("liquid glass luma staging buffer"),
                    size: target_cap,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                self.slots[idx].capacity = target_cap;
            }
            return Some(&mut self.slots[idx]);
        }
        if self.slots.len() >= LUMA_RING_SLOTS {
            return None;
        }
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("liquid glass luma staging buffer"),
            size: target_cap,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        self.slots.push(LumaSlot {
            buffer,
            capacity: target_cap,
            state: LumaSlotState::Idle,
        });
        self.slots.last_mut()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_copy(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        surface_id: u64,
        pyramid: &PyramidPool,
        lowest_mip: u32,
        crop: ScissorRect,
        shape_scissor: ScissorRect,
    ) {
        if self.has_in_flight_for(surface_id) || crop.is_empty() || shape_scissor.is_empty() {
            return;
        }
        let now = Instant::now();
        let next_throttle = match self.last_recorded.get(&surface_id).copied() {
            Some((last, burst)) => {
                if now.saturating_duration_since(last) >= LUMA_MIN_INTERVAL {
                    (now, 1)
                } else if burst < LUMA_BURST_ALLOW {
                    (last, burst + 1)
                } else {
                    return;
                }
            }
            None => (now, 1),
        };
        let lowest_mip = lowest_mip.min(pyramid.mip_count.saturating_sub(1));
        let (lw, lh) = mip_size_at((crop.width, crop.height), lowest_mip);
        let (tex_lw, tex_lh) = mip_size_at(pyramid.size, lowest_mip);
        let max_w = lw.min(tex_lw).max(1);
        let max_h = lh.min(tex_lh).max(1);

        let rel_x = shape_scissor.x.saturating_sub(crop.x);
        let rel_y = shape_scissor.y.saturating_sub(crop.y);
        let shift = lowest_mip.min(31);
        let denom = 1u32 << shift;
        let mip_x = (rel_x >> shift).min(max_w.saturating_sub(1));
        let mip_y = (rel_y >> shift).min(max_h.saturating_sub(1));
        let mip_right = rel_x
            .saturating_add(shape_scissor.width)
            .div_ceil(denom)
            .clamp(mip_x + 1, max_w);
        let mip_bottom = rel_y
            .saturating_add(shape_scissor.height)
            .div_ceil(denom)
            .clamp(mip_y + 1, max_h);
        let copy_w = mip_right.saturating_sub(mip_x).max(1);
        let copy_h = mip_bottom.saturating_sub(mip_y).max(1);

        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let unpadded = copy_w.saturating_mul(BYTES_PER_PIXEL as u32);
        let padded_bytes_per_row = unpadded.div_ceil(align).saturating_mul(align);
        let byte_len = u64::from(padded_bytes_per_row).saturating_mul(u64::from(copy_h));
        let Some(slot) = self.acquire_slot(device, byte_len) else {
            return;
        };

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &pyramid.texture,
                mip_level: lowest_mip,
                origin: wgpu::Origin3d {
                    x: mip_x,
                    y: mip_y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &slot.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(copy_h),
                },
            },
            wgpu::Extent3d {
                width: copy_w,
                height: copy_h,
                depth_or_array_layers: 1,
            },
        );
        slot.state = LumaSlotState::Recorded {
            surface_id,
            width: copy_w,
            height: copy_h,
            padded_bytes_per_row,
            byte_len,
        };
        self.last_recorded.insert(surface_id, next_throttle);
    }

    pub(super) fn begin_pending_maps(&mut self) {
        for slot in &mut self.slots {
            if let LumaSlotState::Recorded {
                surface_id,
                width,
                height,
                padded_bytes_per_row,
                byte_len,
            } = slot.state
            {
                let ready = Arc::new(AtomicU8::new(LUMA_READY_PENDING));
                let ready_cb = Arc::clone(&ready);
                slot.buffer
                    .slice(..byte_len)
                    .map_async(wgpu::MapMode::Read, move |res| {
                        let code = if res.is_ok() {
                            LUMA_READY_OK
                        } else {
                            LUMA_READY_ERR
                        };
                        ready_cb.store(code, Ordering::Release);
                    });
                slot.state = LumaSlotState::Mapping {
                    surface_id,
                    width,
                    height,
                    padded_bytes_per_row,
                    byte_len,
                    ready,
                };
            }
        }
    }

    pub(super) fn poll_readings(&mut self, device: &wgpu::Device) -> Vec<(u64, f32)> {
        self.begin_pending_maps();
        if !self.has_pending() {
            return Vec::new();
        }
        let _ = device.poll(wgpu::PollType::Poll);
        let mut readings = Vec::new();
        for slot in &mut self.slots {
            let status = match &slot.state {
                LumaSlotState::Mapping { ready, .. } => ready.load(Ordering::Acquire),
                _ => continue,
            };
            match status {
                LUMA_READY_OK => {
                    let LumaSlotState::Mapping {
                        surface_id,
                        width,
                        height,
                        padded_bytes_per_row,
                        byte_len,
                        ..
                    } = slot.state
                    else {
                        continue;
                    };
                    let luma = slot
                        .buffer
                        .slice(..byte_len)
                        .get_mapped_range()
                        .ok()
                        .and_then(|view| {
                            crate::glass::tone::compute_premultiplied_luma_for_format(
                                &view,
                                width,
                                height,
                                padded_bytes_per_row,
                                self.is_bgra,
                                self.is_srgb,
                            )
                        });
                    slot.buffer.unmap();
                    slot.state = LumaSlotState::Idle;
                    if let Some(luma) = luma {
                        readings.push((surface_id, luma));
                    }
                }
                LUMA_READY_ERR => {
                    slot.state = LumaSlotState::Idle;
                }
                _ => {}
            }
        }
        readings
    }
}
