//! Batch upright terminal CJK glyphs on the shared Direct2D target. Each
//! padded slot has an integer baseline; only its alpha enters the R8 atlas.
use super::*;
use crate::{GlyphBitmapBounds, GlyphKey};
use anyhow::{Result, anyhow, ensure};

type Coverage = (GlyphBitmapBounds, Vec<u8>);

impl SequencePresenter {
    pub(in crate::backend::dwrite) fn raster_cjk(
        &mut self,
        session: &DirectWriteSession,
        keys: &[GlyphKey],
    ) -> Result<Vec<Option<Coverage>>> {
        self.ensure_offscreen(session);
        let off = self
            .offscreen
            .as_ref()
            .ok_or_else(|| anyhow!("no Direct2D target"))?;
        let context = &off.context;
        // Keep the grayscale coverage linear: the terminal shader already
        // applies the foreground-dependent correction after sampling.
        unsafe {
            let defaults = session.factory.CreateRenderingParams()?;
            let neutral = session.factory.CreateCustomRenderingParams(
                1.0,
                0.0,
                0.0,
                defaults.GetClearTypeLevel(),
                defaults.GetPixelGeometry(),
                defaults.GetRenderingMode(),
                DWRITE_GRID_FIT_MODE_DEFAULT,
            )?;
            let brush = context.CreateSolidColorBrush(&rgba_color([255; 4]), None)?;
            let saved = context.GetTextRenderingParams().ok();
            context.SetTextRenderingParams(&neutral);
            let result = off.draw_cjk(session, keys, &brush);
            context.SetTextRenderingParams(saved.as_ref());
            result
        }
    }
}

impl Offscreen {
    fn draw_cjk(
        &self,
        session: &DirectWriteSession,
        keys: &[GlyphKey],
        brush: &ID2D1SolidColorBrush,
    ) -> Result<Vec<Option<Coverage>>> {
        let em = keys.iter().map(|k| k.size.get()).fold(0.0, f32::max);
        ensure!(
            em <= (SEQUENCE_TILE_SIDE / 2 - 4) as f32,
            "oversized CJK glyph"
        );
        let side = 2 * (em.ceil() as u32 + 4);
        let cols = SEQUENCE_TILE_SIDE / side;
        let mut output = Vec::with_capacity(keys.len());
        let faces = session.faces.borrow();
        for batch in keys.chunks((cols * cols) as usize) {
            let mut slots = Vec::with_capacity(batch.len());
            for (index, key) in batch.iter().enumerate() {
                let face = faces
                    .get(key.face_id)
                    .ok_or_else(|| anyhow!("missing CJK face"))?;
                let glyph = u16::try_from(key.glyph_id.get())?;
                let mut metrics = DWRITE_FONT_METRICS::default();
                unsafe { face.GetMetrics(&mut metrics) };
                ensure!(metrics.designUnitsPerEm != 0, "zero design units");
                let px = key.size.get();
                let advance = super::super::design_advance(face, glyph)?
                    * (px / f32::from(metrics.designUnitsPerEm));
                let x = index as u32 % cols * side;
                let y = index as u32 / cols * side;
                slots.push((face, glyph, advance, px, x, y));
            }

            let baseline_x = side / 4;
            let baseline_y = side * 3 / 4;
            let region = D2D_RECT_U {
                left: 0,
                top: 0,
                right: cols.min(batch.len() as u32) * side,
                bottom: (batch.len() as u32).div_ceil(cols) * side,
            };
            unsafe {
                self.context.BeginDraw();
                self.context.Clear(Some(&D2D1_COLOR_F::default()));
                for &(face, glyph, advance, px, x, y) in &slots {
                    let run = RunGuard(DWRITE_GLYPH_RUN {
                        fontFace: std::mem::ManuallyDrop::new(Some(face.clone())),
                        fontEmSize: px,
                        glyphCount: 1,
                        glyphIndices: &glyph,
                        glyphAdvances: &advance,
                        ..Default::default()
                    });
                    let clip = D2D_RECT_F {
                        left: x as f32,
                        top: y as f32,
                        right: (x + side) as f32,
                        bottom: (y + side) as f32,
                    };
                    self.context
                        .PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
                    self.context.DrawGlyphRun(
                        Vector2 {
                            X: (x + baseline_x) as f32,
                            Y: (y + baseline_y) as f32,
                        },
                        &run.0,
                        None,
                        brush,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    self.context.PopAxisAlignedClip();
                }
                self.context.EndDraw(None, None)?;
                self.readback
                    .CopyFromBitmap(None, &self.target, Some(&region))?;
                let mapped = self.readback.Map(D2D1_MAP_OPTIONS_READ)?;
                // Slots lie entirely within the copied rectangle. Never expose
                // row padding or retain a mapped pointer past Unmap.
                for &(_, _, advance, _, x, y) in &slots {
                    let row = |j: usize| {
                        let offset = (y as usize + j) * mapped.pitch as usize + x as usize * 4;
                        std::slice::from_raw_parts(mapped.bits.add(offset), side as usize * 4)
                    };
                    output.push(crop_alpha(side as usize, row, advance));
                }
                self.readback.Unmap()?;
            }
        }
        Ok(output)
    }
}

fn crop_alpha<'a>(
    side: usize,
    row: impl Fn(usize) -> &'a [u8],
    advance_width: f32,
) -> Option<Coverage> {
    let (mut left, mut top, mut right, mut bottom) = (side, side, 0, 0);
    for y in 0..side {
        for (x, pixel) in row(y).chunks_exact(4).enumerate() {
            if pixel[3] != 0 {
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = y + 1;
            }
        }
    }
    if left == side || left == 0 || top == 0 || right == side || bottom == side {
        return None;
    }
    let bounds = GlyphBitmapBounds {
        width: right - left,
        height: bottom - top,
        bearing_x: left as i32 - (side / 4) as i32,
        bearing_y: (side * 3 / 4) as i32 - bottom as i32,
        advance_width,
    };
    let mut pixels = Vec::with_capacity(bounds.width * bounds.height);
    for y in top..bottom {
        pixels.extend(row(y)[left * 4..right * 4].chunks_exact(4).map(|p| p[3]));
    }
    Some((bounds, pixels))
}
