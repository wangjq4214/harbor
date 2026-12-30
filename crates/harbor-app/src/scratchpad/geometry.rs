const SCRATCHPAD_EDGE_MARGIN: f32 = 8.0;
const SCRATCHPAD_MIN_WIDTH: f32 = 320.0;
const SCRATCHPAD_MIN_HEIGHT: f32 = 200.0;
const SCRATCHPAD_DEFAULT_MAX_WIDTH: f32 = 960.0;
const SCRATCHPAD_DEFAULT_MAX_HEIGHT: f32 = 620.0;

/// Edge or corner handle used to resize the floating scratchpad window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScratchpadResizeEdge {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

/// Floating window bounds in logical DIPs relative to the main workspace portal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScratchpadRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl ScratchpadRect {
    /// Computes the initial centered / lower-center floating bounds for a viewport.
    pub fn default_for_viewport(viewport_w: f32, viewport_h: f32) -> Self {
        let margin = SCRATCHPAD_EDGE_MARGIN;
        let avail_w = (viewport_w - 2.0 * margin).max(1.0);
        let avail_h = (viewport_h - 2.0 * margin).max(1.0);
        let min_w = SCRATCHPAD_MIN_WIDTH.min(avail_w);
        let min_h = SCRATCHPAD_MIN_HEIGHT.min(avail_h);
        let width =
            (viewport_w * 0.64).clamp(min_w, SCRATCHPAD_DEFAULT_MAX_WIDTH.min(avail_w).max(min_w));
        let height =
            (viewport_h * 0.48).clamp(min_h, SCRATCHPAD_DEFAULT_MAX_HEIGHT.min(avail_h).max(min_h));
        let x =
            ((viewport_w - width) * 0.5).clamp(margin, (viewport_w - width - margin).max(margin));
        let y = (viewport_h * 0.56 - height * 0.5)
            .clamp(margin, (viewport_h - height - margin).max(margin));
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Clamps size and origin so the floating window stays within the main window bounds.
    pub fn clamp_to_viewport(self, viewport_w: f32, viewport_h: f32) -> Self {
        let margin = SCRATCHPAD_EDGE_MARGIN;
        let avail_w = (viewport_w - 2.0 * margin).max(1.0);
        let avail_h = (viewport_h - 2.0 * margin).max(1.0);
        let min_w = SCRATCHPAD_MIN_WIDTH.min(avail_w);
        let min_h = SCRATCHPAD_MIN_HEIGHT.min(avail_h);
        let width = if self.width.is_finite() {
            self.width.clamp(min_w, avail_w)
        } else {
            min_w
        };
        let height = if self.height.is_finite() {
            self.height.clamp(min_h, avail_h)
        } else {
            min_h
        };
        let max_x = (viewport_w - width - margin).max(margin);
        let max_y = (viewport_h - height - margin).max(margin);
        let x = if self.x.is_finite() {
            self.x.clamp(margin, max_x)
        } else {
            margin
        };
        let y = if self.y.is_finite() {
            self.y.clamp(margin, max_y)
        } else {
            margin
        };
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Translates the floating window by `(dx, dy)` while clamping within the viewport.
    pub fn translated(self, dx: f32, dy: f32, viewport_w: f32, viewport_h: f32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            width: self.width,
            height: self.height,
        }
        .clamp_to_viewport(viewport_w, viewport_h)
    }

    /// Resizes along `edge` by `(dx, dy)` without drifting the opposite edge.
    pub fn resized(
        self,
        edge: ScratchpadResizeEdge,
        dx: f32,
        dy: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) -> Self {
        let clamped = self.clamp_to_viewport(viewport_w, viewport_h);
        let margin = SCRATCHPAD_EDGE_MARGIN;
        let avail_w = (viewport_w - 2.0 * margin).max(1.0);
        let avail_h = (viewport_h - 2.0 * margin).max(1.0);
        let min_w = SCRATCHPAD_MIN_WIDTH.min(avail_w);
        let min_h = SCRATCHPAD_MIN_HEIGHT.min(avail_h);
        let max_x = (viewport_w - margin).max(margin + min_w);
        let max_y = (viewport_h - margin).max(margin + min_h);

        let right = clamped.x + clamped.width;
        let bottom = clamped.y + clamped.height;

        let (x, width) = match edge {
            ScratchpadResizeEdge::West
            | ScratchpadResizeEdge::NorthWest
            | ScratchpadResizeEdge::SouthWest => {
                let left = (clamped.x + dx).clamp(margin, (right - min_w).max(margin));
                (left, (right - left).max(min_w))
            }
            ScratchpadResizeEdge::East
            | ScratchpadResizeEdge::NorthEast
            | ScratchpadResizeEdge::SouthEast => {
                let new_right = (right + dx).clamp(clamped.x + min_w, max_x);
                (clamped.x, (new_right - clamped.x).max(min_w))
            }
            ScratchpadResizeEdge::North | ScratchpadResizeEdge::South => (clamped.x, clamped.width),
        };

        let (y, height) = match edge {
            ScratchpadResizeEdge::North
            | ScratchpadResizeEdge::NorthWest
            | ScratchpadResizeEdge::NorthEast => {
                let top = (clamped.y + dy).clamp(margin, (bottom - min_h).max(margin));
                (top, (bottom - top).max(min_h))
            }
            ScratchpadResizeEdge::South
            | ScratchpadResizeEdge::SouthWest
            | ScratchpadResizeEdge::SouthEast => {
                let new_bottom = (bottom + dy).clamp(clamped.y + min_h, max_y);
                (clamped.y, (new_bottom - clamped.y).max(min_h))
            }
            ScratchpadResizeEdge::East | ScratchpadResizeEdge::West => (clamped.y, clamped.height),
        };

        Self {
            x,
            y,
            width,
            height,
        }
        .clamp_to_viewport(viewport_w, viewport_h)
    }
}
