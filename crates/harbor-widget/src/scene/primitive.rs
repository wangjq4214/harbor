use crate::DecorationError;
use crate::layout::{Point, Rect};
use crate::renderer::Viewport;
use std::sync::Arc;

// ── VisualTransform & LensCaptureMarker ─────────────────────────────────────

/// Layout-neutral 2D visual transform applied during GPU encoding without
/// altering layout geometry or triggering relayout.
///
/// Transforms points around `origin` in logical window coordinates:
/// `x' = origin.x + (x - origin.x) * scale_x + translate_x`
/// `y' = origin.y + (y - origin.y) * scale_y + translate_y`
///
/// When [`Self::is_identity`] is true, renderers bypass all transform math so
/// resting UI text, icons, and glass stay pixel-exact with zero resampling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisualTransform {
    pub origin: Point,
    pub scale_x: f32,
    pub scale_y: f32,
    pub translate_x: f32,
    pub translate_y: f32,
}

impl Default for VisualTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl VisualTransform {
    /// Identity visual transform (`scale = (1, 1)`, `translate = (0, 0)`).
    pub const IDENTITY: Self = Self {
        origin: Point::ZERO,
        scale_x: 1.0,
        scale_y: 1.0,
        translate_x: 0.0,
        translate_y: 0.0,
    };

    /// Creates a validated 2D visual transform.
    ///
    /// Rejects non-finite components and non-positive scales (`<= 0.0`).
    pub fn new(
        origin: Point,
        scale_x: f32,
        scale_y: f32,
        translate_x: f32,
        translate_y: f32,
    ) -> Result<Self, DecorationError> {
        let candidate = Self {
            origin,
            scale_x,
            scale_y,
            translate_x,
            translate_y,
        };
        candidate.validate()
    }

    /// Validates that all components are finite and `scale_x > 0`, `scale_y > 0`.
    pub fn validate(self) -> Result<Self, DecorationError> {
        for (field, value) in [
            ("transform.origin.x", self.origin.x),
            ("transform.origin.y", self.origin.y),
            ("transform.scale_x", self.scale_x),
            ("transform.scale_y", self.scale_y),
            ("transform.translate_x", self.translate_x),
            ("transform.translate_y", self.translate_y),
        ] {
            if !value.is_finite() {
                return Err(DecorationError::NonFinite { field });
            }
        }
        if self.scale_x <= 0.0 {
            return Err(DecorationError::Negative {
                field: "transform.scale_x",
            });
        }
        if self.scale_y <= 0.0 {
            return Err(DecorationError::Negative {
                field: "transform.scale_y",
            });
        }
        Ok(self)
    }

    /// Returns `true` when this transform is a no-op (`scale == (1, 1)` and `translate == (0, 0)`),
    /// enabling the zero-resampling fast path in `QuadRenderer` and `TextRenderer`.
    #[inline]
    pub fn is_identity(&self) -> bool {
        self.scale_x == 1.0
            && self.scale_y == 1.0
            && self.translate_x == 0.0
            && self.translate_y == 0.0
    }

    /// Transforms a logical point. Returns `p` unchanged on the identity fast path.
    #[inline]
    pub fn transform_point(&self, p: Point) -> Point {
        if self.is_identity() {
            return p;
        }
        Point::new(
            self.origin.x + (p.x - self.origin.x) * self.scale_x + self.translate_x,
            self.origin.y + (p.y - self.origin.y) * self.scale_y + self.translate_y,
        )
    }

    /// Applies the inverse visual transform to a logical point.
    ///
    /// Returns `Some(p)` unchanged on the identity fast path, and `None` if the
    /// transform is non-invertible (non-finite components, non-positive scales,
    /// or non-finite result).
    #[inline]
    pub(crate) fn inverse_transform_point(&self, p: Point) -> Option<Point> {
        if self.is_identity() {
            return Some(p);
        }
        if self.validate().is_err() || !p.x.is_finite() || !p.y.is_finite() {
            return None;
        }
        let x = self.origin.x + (p.x - self.origin.x - self.translate_x) / self.scale_x;
        let y = self.origin.y + (p.y - self.origin.y - self.translate_y) / self.scale_y;
        (x.is_finite() && y.is_finite()).then_some(Point::new(x, y))
    }

    /// Transforms a logical rectangle. Returns `rect` unchanged on the identity fast path.
    #[inline]
    pub fn transform_rect(&self, rect: Rect) -> Rect {
        if self.is_identity() {
            return rect;
        }
        Rect {
            min: self.transform_point(rect.min),
            max: self.transform_point(rect.max),
        }
    }

    /// Scales corner radii by the minimum axis scale so rounded corners stay valid
    /// inside non-uniformly scaled shapes. Returns `radii` unchanged at identity.
    #[inline]
    pub fn transform_radii(&self, radii: [f32; 4]) -> [f32; 4] {
        if self.is_identity() {
            return radii;
        }
        let s = self.scale_x.min(self.scale_y);
        [radii[0] * s, radii[1] * s, radii[2] * s, radii[3] * s]
    }

    /// Conservative scalar scale factor (`min(scale_x, scale_y)`) for scalar stroke/blur radii.
    #[inline]
    pub fn min_scale(&self) -> f32 {
        self.scale_x.min(self.scale_y)
    }

    /// Composes `self` (outer) with `inner` so `composed.transform_point(p) == self.transform_point(inner.transform_point(p))`.
    pub fn compose(&self, inner: VisualTransform) -> VisualTransform {
        if self.is_identity() {
            return inner;
        }
        if inner.is_identity() {
            return *self;
        }
        let inner_tx = inner.origin.x * (1.0 - inner.scale_x) + inner.translate_x;
        let inner_ty = inner.origin.y * (1.0 - inner.scale_y) + inner.translate_y;
        let outer_tx = self.origin.x * (1.0 - self.scale_x) + self.translate_x;
        let outer_ty = self.origin.y * (1.0 - self.scale_y) + self.translate_y;
        VisualTransform {
            origin: Point::ZERO,
            scale_x: self.scale_x * inner.scale_x,
            scale_y: self.scale_y * inner.scale_y,
            translate_x: self.scale_x * inner_tx + outer_tx,
            translate_y: self.scale_y * inner_ty + outer_ty,
        }
    }
}

/// Marks a scene item as participating in a scoped foreground lens content capture (`uContent`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LensCaptureMarker {
    /// Foreground content item (label, icon, quad) rasterized into `uContent` for `scope_id`.
    Content { scope_id: u64 },
    /// Lifted `Lens` glass primitive that binds and refracts `uContent` from `scope_id`.
    Lens { scope_id: u64 },
}

// ── Color ───────────────────────────────────────────────────────────────────

/// RGBA color with linear f32 components.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const WHITE: Self = Color {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    pub const BLACK: Self = Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    pub const RED: Self = Color {
        r: 1.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    pub const GREEN: Self = Color {
        r: 0.0,
        g: 1.0,
        b: 0.0,
        a: 1.0,
    };
    pub const BLUE: Self = Color {
        r: 0.0,
        g: 0.0,
        b: 1.0,
        a: 1.0,
    };
    pub const TRANSPARENT: Self = Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };

    /// Returns true when every linear RGBA component is finite.
    pub fn is_finite(&self) -> bool {
        self.r.is_finite() && self.g.is_finite() && self.b.is_finite() && self.a.is_finite()
    }

    pub fn to_array(&self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }

    /// Converts standard sRGB channels (`0.0..=1.0`) to linear-light [`Color`],
    /// keeping `a` linear.
    pub fn from_srgb(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self {
            r: srgb_to_linear(r),
            g: srgb_to_linear(g),
            b: srgb_to_linear(b),
            a,
        }
    }

    /// Converts 8-bit sRGB channels (`0..=255`) to linear-light [`Color`],
    /// keeping `a` linear.
    pub fn from_srgb_u8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self::from_srgb(
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
            f32::from(a) / 255.0,
        )
    }
}

fn srgb_to_linear(channel: f32) -> f32 {
    if !channel.is_finite() {
        return channel;
    }
    if channel <= 0.04045 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

// ── Primitive ────────────────────────────────────────────────────────────────

/// Stable identifier for a cached text run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextRunId(u64);

impl TextRunId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

impl From<u64> for TextRunId {
    fn from(value: u64) -> Self {
        Self::new(value)
    }
}

impl PartialEq<u64> for TextRunId {
    fn eq(&self, other: &u64) -> bool {
        self.0 == *other
    }
}

/// Stable identifier connecting an external primitive with its callbacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExternalDrawId(u64);

impl ExternalDrawId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }

    pub fn checked_add(self, rhs: u64) -> Option<Self> {
        self.0.checked_add(rhs).map(Self)
    }
}
impl PartialEq<u64> for ExternalDrawId {
    fn eq(&self, other: &u64) -> bool {
        self.0 == *other
    }
}

impl std::borrow::Borrow<u64> for ExternalDrawId {
    fn borrow(&self) -> &u64 {
        &self.0
    }
}

impl From<u64> for ExternalDrawId {
    fn from(value: u64) -> Self {
        Self::new(value)
    }
}

impl std::fmt::Display for ExternalDrawId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

/// Physical-pixel rounded clip forwarded to self-clipping external surfaces so
/// they can clip directly in their own fragment shaders without an offscreen pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExternalRoundedClip {
    /// Physical pixel bounds `[x0, y0, x1, y1]`.
    pub rect: [f32; 4],
    /// Physical pixel corner radii `[top_left, top_right, bottom_right, bottom_left]`.
    pub radii: [f32; 4],
    /// When `true`, clip with binary `HardEdge` coverage instead of smooth anti-aliasing.
    pub hard_edge: bool,
}

/// Immutable geometry context for one retained external draw invocation.
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalDrawContext {
    /// Logical allocation in dp.
    pub logical_rect: Rect,
    /// Current frame viewport (physical size and scale).
    pub viewport: Viewport,
    rounded_clip: Option<ExternalRoundedClip>,
}

impl ExternalDrawContext {
    pub fn new(logical_rect: Rect, viewport: Viewport) -> Self {
        Self {
            logical_rect,
            viewport,
            rounded_clip: None,
        }
    }

    pub fn with_rounded_clip(mut self, rounded_clip: Option<ExternalRoundedClip>) -> Self {
        self.rounded_clip = rounded_clip;
        self
    }

    pub const fn rounded_clip(&self) -> Option<ExternalRoundedClip> {
        self.rounded_clip
    }

    pub fn scale_factor(&self) -> f32 {
        self.viewport.scale_factor
    }

    pub fn surface_size(&self) -> (u32, u32) {
        self.viewport.physical_size
    }

    /// Surface-clipped physical allocation origin and size (pixels), matching the draw scissor.
    pub fn physical_allocation(&self) -> (f32, f32, u32, u32) {
        let scissor = self.scissor_rect();
        (
            scissor.x as f32,
            scissor.y as f32,
            scissor.width,
            scissor.height,
        )
    }

    /// Clamped physical scissor `(x, y, width, height)` for wgpu.
    /// Clamped physical scissor for wgpu.
    pub fn scissor_rect(&self) -> ScissorRect {
        Self::compute_scissor(self.logical_rect, self.scale_factor(), self.surface_size())
    }

    pub(crate) fn compute_scissor(
        logical_rect: Rect,
        scale: f32,
        (surf_w, surf_h): (u32, u32),
    ) -> ScissorRect {
        if surf_w == 0 || surf_h == 0 {
            return ScissorRect::ZERO;
        }

        let left = (logical_rect.min.x * scale).floor() as i64;
        let top = (logical_rect.min.y * scale).floor() as i64;
        let right = (logical_rect.max.x * scale).ceil() as i64;
        let bottom = (logical_rect.max.y * scale).ceil() as i64;

        let clip_left = left.clamp(0, surf_w as i64);
        let clip_top = top.clamp(0, surf_h as i64);
        let clip_right = right.clamp(0, surf_w as i64);
        let clip_bottom = bottom.clamp(0, surf_h as i64);

        let width = (clip_right - clip_left).max(0) as u32;
        let height = (clip_bottom - clip_top).max(0) as u32;
        ScissorRect::new(clip_left as u32, clip_top as u32, width, height)
    }

    pub fn is_empty(&self) -> bool {
        self.scissor_rect().is_empty()
    }
}

/// Physical scissor rectangle with origin and extent in device pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScissorRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl ScissorRect {
    pub const ZERO: Self = Self {
        x: 0,
        y: 0,
        width: 0,
        height: 0,
    };

    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub fn intersect(&self, other: &Self) -> Self {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self
            .x
            .saturating_add(self.width)
            .min(other.x.saturating_add(other.width));
        let bottom = self
            .y
            .saturating_add(self.height)
            .min(other.y.saturating_add(other.height));
        Self {
            x: left,
            y: top,
            width: right.saturating_sub(left),
            height: bottom.saturating_sub(top),
        }
    }

    pub fn intersects(&self, other: &Self) -> bool {
        !self.intersect(other).is_empty()
    }

    pub fn union(&self, other: &Self) -> Self {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        let left = self.x.min(other.x);
        let top = self.y.min(other.y);
        let right = self
            .x
            .saturating_add(self.width)
            .max(other.x.saturating_add(other.width));
        let bottom = self
            .y
            .saturating_add(self.height)
            .max(other.y.saturating_add(other.height));
        Self {
            x: left,
            y: top,
            width: right.saturating_sub(left),
            height: bottom.saturating_sub(top),
        }
    }

    pub const fn as_tuple(&self) -> (u32, u32, u32, u32) {
        (self.x, self.y, self.width, self.height)
    }
}

impl PartialEq<(u32, u32, u32, u32)> for ScissorRect {
    fn eq(&self, other: &(u32, u32, u32, u32)) -> bool {
        self.as_tuple() == *other
    }
}

impl PartialEq<ScissorRect> for (u32, u32, u32, u32) {
    fn eq(&self, other: &ScissorRect) -> bool {
        *self == other.as_tuple()
    }
}

impl From<(u32, u32, u32, u32)> for ScissorRect {
    fn from((x, y, width, height): (u32, u32, u32, u32)) -> Self {
        Self::new(x, y, width, height)
    }
}

impl From<ScissorRect> for (u32, u32, u32, u32) {
    fn from(rect: ScissorRect) -> Self {
        rect.as_tuple()
    }
}

/// Whether this external paint may upload live content or must replay last GPU state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalDrawMode {
    /// Provider prepares current content, then draws.
    Live,
    /// Provider draws last committed buffers only.
    Retain,
}

impl ExternalDrawMode {
    /// Live when this id is eligible or the pass is a deferred-external commit.
    pub const fn from_eligibility(eligible: bool, commit: bool) -> Self {
        if eligible || commit {
            Self::Live
        } else {
            Self::Retain
        }
    }
}
/// Frame-scoped GPU capabilities offered to external widget drawing.
#[derive(Clone, Copy)]
pub struct ExternalDrawGpu<'frame> {
    device: &'frame wgpu::Device,
    queue: &'frame wgpu::Queue,
    target_format: wgpu::TextureFormat,
}

impl<'frame> ExternalDrawGpu<'frame> {
    pub fn new(
        device: &'frame wgpu::Device,
        queue: &'frame wgpu::Queue,
        target_format: wgpu::TextureFormat,
    ) -> Self {
        Self {
            device,
            queue,
            target_format,
        }
    }

    pub fn device(self) -> &'frame wgpu::Device {
        self.device
    }

    pub fn queue(self) -> &'frame wgpu::Queue {
        self.queue
    }

    pub const fn target_format(self) -> wgpu::TextureFormat {
        self.target_format
    }
}

/// Signature for an external draw callback.
///
/// Called by [`crate::runtime::Runtime::encode`] when a [`Primitive::External`] is
/// encountered. The callback receives the draw ID, geometry, frame-scoped GPU access, the
/// active RenderPass (with scissor already set), and whether this pass may upload live content.
pub type ExternalDrawFn<'a> = dyn Fn(
        ExternalDrawId,
        &ExternalDrawContext,
        ExternalDrawGpu<'_>,
        &mut wgpu::RenderPass<'_>,
        ExternalDrawMode,
    ) + 'a;

/// Focused external widget provider for host-neutral IME allowance and candidate geometry.
pub type ExternalImeFn =
    dyn Fn(ExternalDrawId, &ExternalDrawContext) -> Option<crate::effects::ImeEffect>;

/// Reports the physical pixel rectangle that will change when an external surface draws
/// this frame, or `None` when the prior committed pixels remain valid (allowing cached
/// backdrop filters above the surface to stay warm).
pub type ExternalDamageFn = dyn Fn(ExternalDrawId, &ExternalDrawContext) -> Option<ScissorRect>;

/// Widget-neutral scheduling snapshot from one external schedule provider.
///
/// Mirrors terminal Frame Demand shape without depending on harbor-terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExternalScheduleDemand {
    /// True when the host should request a frame before waiting on `deadline`.
    pub redraw_now: bool,
    /// Earliest next animation/deadline boundary, when one is active.
    pub deadline: Option<std::time::Instant>,
    /// False when an ordinary present should be deferred. Default empty demand is eligible.
    pub ordinary_present_eligible: bool,
}

impl ExternalScheduleDemand {
    /// Empty demand used when a provider has nothing to schedule.
    pub const fn empty() -> Self {
        Self {
            redraw_now: false,
            deadline: None,
            ordinary_present_eligible: true,
        }
    }
}

impl Default for ExternalScheduleDemand {
    fn default() -> Self {
        Self::empty()
    }
}

/// Signature for an external schedule callback.
///
/// Invoked by [`crate::runtime::Runtime::update`] before idle wait selection.
/// Providers may only report demand — they must not acquire, submit, or present.
pub type ExternalScheduleFn = dyn Fn(ExternalDrawId, std::time::Instant) -> ExternalScheduleDemand;

/// Opaque multi-shape list attached to a merged [`Primitive::Glass`] item.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GlassShapes(pub(crate) Vec<crate::glass::GlassShape>);

impl GlassShapes {
    /// Number of melted shapes in this glass primitive (`0` for single-shape primitives).
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` when no multi-shape entries are attached (single-shape primitive).
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn as_slice(&self) -> &[crate::glass::GlassShape] {
        &self.0
    }
}

/// Opaque Liquid Glass surface specification carried by [`Primitive::Glass`].
///
/// Exposes high-level semantic inspection without leaking internal optical recipes
/// or shader parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassSurfaceSpec(pub(crate) crate::glass::GlassSpec);

impl GlassSurfaceSpec {
    pub(crate) const fn inner(self) -> crate::glass::GlassSpec {
        self.0
    }

    /// High-level semantic [`crate::GlassStyle`] equivalent of this surface.
    pub const fn style(self) -> crate::GlassStyle {
        crate::GlassStyle::from_spec(self.0)
    }

    /// Optical density variant (`Regular` or `Clear`).
    pub const fn variant(self) -> crate::GlassVariant {
        self.style().variant
    }

    /// Tone mode (`Auto`, `Light`, or `Dark`).
    pub const fn tone_mode(self) -> crate::GlassToneMode {
        self.style().tone
    }

    /// Whether the surface targets a dark base appearance.
    pub const fn is_dark(self) -> bool {
        self.0.dark
    }

    /// Optional tint color applied to the surface.
    pub const fn tint(self) -> Option<Color> {
        self.0.tint
    }

    /// Visual outset (drop shadow and outward hairline) in logical dp for `rect`
    /// at `scale_factor`. Never alters layout or hit-test bounds.
    pub fn visual_outset(self, rect: Rect, scale_factor: f32) -> crate::Insets {
        let side = rect.size().width.min(rect.size().height);
        let recipe = self.0.resolve_recipe(side);
        let out = crate::glass::outset(&recipe, scale_factor);
        crate::Insets {
            top: out.top,
            right: out.right,
            bottom: out.bottom,
            left: out.left,
        }
    }
}

impl PartialEq<crate::GlassStyle> for GlassSurfaceSpec {
    fn eq(&self, other: &crate::GlassStyle) -> bool {
        self.style() == *other
    }
}

/// Standardized draw input produced by widgets during the paint pass.
#[derive(Clone, Debug, PartialEq)]
pub enum Primitive {
    /// A solid or gradient fill with per-corner radii.
    Quad {
        rect: Rect,
        paint: crate::paint::Paint,
        corner_radii: [f32; 4],
    },
    /// A built-in vector icon rendered independently of the text atlas.
    Icon {
        icon: crate::icon::LucideIcon,
        rect: Rect,
        color: Color,
    },
    /// Text rendered at UI font size * `scale`.
    /// Layout and rasterization use the same finite, positive scale.
    Text {
        text: Arc<str>,
        origin: Point,
        color: Color,
        scale: f32,
    },
    /// A uniform-width outline with solid or gradient paint and per-corner radii.
    Border {
        rect: Rect,
        width: f32,
        paint: crate::paint::Paint,
        corner_radii: [f32; 4],
    },
    /// A bounded outer-only rounded shadow in logical pixels.
    ///
    /// `rect` bounds raster coverage; `shape_rect` is the unblurred rounded
    /// shadow shape after offset and spread. `occluder_rect` is the original
    /// decorated box whose interior must remain free of outer-shadow coverage.
    OuterShadow {
        rect: Rect,
        shape_rect: Rect,
        occluder_rect: Rect,
        color: Color,
        corner_radii: [f32; 4],
        occluder_radii: [f32; 4],
        blur_radius: f32,
    },
    /// Native iOS 27 Liquid Glass surface evaluated via the shared Mipmap blur pyramid
    /// and single-pass optical fragment shader. Visual outset (drop shadow and outward
    /// hairline) extends beyond `rect` without changing layout or hit-testing bounds.
    ///
    /// When `shapes` is empty, `(rect, corner_radii)` defines the single glass shape.
    /// When `shapes` is non-empty (up to 8 shapes), `rect` is the union bounding box
    /// and `shapes` are melted/softened together in one SDF.
    Glass {
        rect: Rect,
        corner_radii: [f32; 4],
        shapes: GlassShapes,
        melt: f32,
        soft: f32,
        spec: GlassSurfaceSpec,
    },
    /// Directional 5-band smooth progressive blur sampling the shared Mipmap pyramid
    /// along configured `(top, right, bottom, left)` edge distances (in logical dp).
    ProgressiveBlur {
        rect: Rect,
        corner_radii: [f32; 4],
        edges: [f32; 4],
        max_blur: f32,
    },
    External {
        draw: ExternalDrawId,
        rect: crate::layout::Rect,
    },
}

impl Primitive {
    /// Creates a solid-color quad with a uniform corner radius.
    pub const fn quad(rect: Rect, color: Color, corner_radius: f32) -> Self {
        Self::Quad {
            rect,
            paint: crate::paint::Paint::Solid(color),
            corner_radii: [corner_radius; 4],
        }
    }

    /// Creates a solid-color quad with independent per-corner radii.
    pub const fn rounded_quad(rect: Rect, color: Color, corner_radii: [f32; 4]) -> Self {
        Self::Quad {
            rect,
            paint: crate::paint::Paint::Solid(color),
            corner_radii,
        }
    }

    /// Creates a painted (solid or gradient) quad with per-corner radii.
    pub const fn painted_quad(
        rect: Rect,
        paint: crate::paint::Paint,
        corner_radii: [f32; 4],
    ) -> Self {
        Self::Quad {
            rect,
            paint,
            corner_radii,
        }
    }

    /// Creates a solid-color uniform border with a uniform corner radius.
    pub const fn border(rect: Rect, width: f32, color: Color, corner_radius: f32) -> Self {
        Self::Border {
            rect,
            width,
            paint: crate::paint::Paint::Solid(color),
            corner_radii: [corner_radius; 4],
        }
    }

    /// Creates a solid-color uniform border with independent per-corner radii.
    pub const fn rounded_border(
        rect: Rect,
        width: f32,
        color: Color,
        corner_radii: [f32; 4],
    ) -> Self {
        Self::Border {
            rect,
            width,
            paint: crate::paint::Paint::Solid(color),
            corner_radii,
        }
    }

    /// Creates a painted (solid or gradient) uniform border with per-corner radii.
    pub const fn painted_border(
        rect: Rect,
        width: f32,
        paint: crate::paint::Paint,
        corner_radii: [f32; 4],
    ) -> Self {
        Self::Border {
            rect,
            width,
            paint,
            corner_radii,
        }
    }

    /// Creates a standard unscaled (`scale = 1.0`) text primitive.
    pub fn text(text: impl Into<Arc<str>>, origin: Point, color: Color) -> Self {
        Self::Text {
            text: text.into(),
            origin,
            color,
            scale: 1.0,
        }
    }

    /// Creates a locally scaled text primitive.
    pub fn scaled_text(text: impl Into<Arc<str>>, origin: Point, color: Color, scale: f32) -> Self {
        Self::Text {
            text: text.into(),
            origin,
            color,
            scale,
        }
    }

    /// Creates a native iOS 27 Liquid Glass primitive backed by the shared Mipmap pyramid.
    pub(crate) const fn glass(
        rect: Rect,
        corner_radii: [f32; 4],
        spec: crate::glass::GlassSpec,
    ) -> Self {
        Self::Glass {
            rect,
            corner_radii,
            shapes: GlassShapes(Vec::new()),
            melt: 0.0,
            soft: 0.0,
            spec: GlassSurfaceSpec(spec),
        }
    }

    /// Creates a multi-shape melted Liquid Glass primitive (up to 8 shapes).
    pub(crate) fn glass_group(
        rect: Rect,
        shapes: Vec<crate::glass::GlassShape>,
        melt: f32,
        soft: f32,
        spec: crate::glass::GlassSpec,
    ) -> Self {
        Self::Glass {
            rect,
            corner_radii: [0.0; 4],
            shapes: GlassShapes(shapes),
            melt,
            soft,
            spec: GlassSurfaceSpec(spec),
        }
    }

    /// Creates a directional 5-band progressive blur primitive sampling the shared Mipmap pyramid.
    pub const fn progressive_blur(
        rect: Rect,
        corner_radii: [f32; 4],
        edges: [f32; 4],
        max_blur: f32,
    ) -> Self {
        Self::ProgressiveBlur {
            rect,
            corner_radii,
            edges,
            max_blur,
        }
    }

    /// Whether this primitive captures and filters background framebuffer pixels.
    pub fn is_backdrop(&self) -> bool {
        matches!(self, Self::Glass { .. } | Self::ProgressiveBlur { .. })
    }

    /// Shared text payload for ordinary and locally scaled labels.
    pub fn text_run(&self) -> Option<(&str, Point, Color, f32)> {
        match self {
            Self::Text {
                text,
                origin,
                color,
                scale,
            } => Some((text, *origin, *color, *scale)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Point, Rect};
    use crate::renderer::Viewport;

    #[test]
    fn color_constants() {
        assert_eq!(Color::WHITE.to_array(), [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(Color::BLACK.to_array(), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(Color::RED.to_array(), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(Color::GREEN.to_array(), [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(Color::BLUE.to_array(), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(Color::TRANSPARENT.to_array(), [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn color_finiteness_checks_every_component() {
        assert!(Color::TRANSPARENT.is_finite());
        for color in [
            Color {
                r: f32::NAN,
                ..Color::WHITE
            },
            Color {
                g: f32::NAN,
                ..Color::WHITE
            },
            Color {
                b: f32::NAN,
                ..Color::WHITE
            },
            Color {
                a: f32::NAN,
                ..Color::WHITE
            },
            Color {
                r: f32::INFINITY,
                ..Color::WHITE
            },
            Color {
                g: f32::INFINITY,
                ..Color::WHITE
            },
            Color {
                b: f32::INFINITY,
                ..Color::WHITE
            },
            Color {
                a: f32::INFINITY,
                ..Color::WHITE
            },
            Color {
                r: f32::NEG_INFINITY,
                ..Color::WHITE
            },
            Color {
                g: f32::NEG_INFINITY,
                ..Color::WHITE
            },
            Color {
                b: f32::NEG_INFINITY,
                ..Color::WHITE
            },
            Color {
                a: f32::NEG_INFINITY,
                ..Color::WHITE
            },
        ] {
            assert!(!color.is_finite());
        }
    }

    #[test]
    fn color_to_array() {
        let c = Color {
            r: 0.5,
            g: 0.25,
            b: 0.75,
            a: 0.9,
        };
        assert_eq!(c.to_array(), [0.5, 0.25, 0.75, 0.9]);
    }

    #[test]
    fn should_report_physical_allocation_from_logical_rect_at_scale() {
        // Arrange
        let rect = Rect::from_min_size(
            Point::new(10.0, 5.0),
            crate::layout::Size::new(200.0, 100.0),
        );
        let context = ExternalDrawContext::new(rect, Viewport::new(800, 600, 2.0));

        // Act
        let (origin_x, origin_y, width, height) = context.physical_allocation();

        // Assert: logical dp is multiplied by scale and floored/ceiled to pixels.
        assert_eq!((origin_x, origin_y), (20.0, 10.0));
        assert_eq!((width, height), (400, 200));
        assert_eq!(context.scale_factor(), 2.0);
        assert_eq!(context.surface_size(), (800, 600));
    }

    #[test]
    fn should_clamp_scissor_rect_to_surface_bounds() {
        // Arrange: rect extends past the right/bottom edge of the surface.
        let rect = Rect::from_min_size(
            Point::new(750.0, 550.0),
            crate::layout::Size::new(100.0, 100.0),
        );
        let context = ExternalDrawContext::new(rect, Viewport::new(800, 600, 1.0));

        // Act
        let scissor = context.scissor_rect();

        // Assert
        assert_eq!(scissor, (750, 550, 50, 50));
        assert!(!context.is_empty());
    }

    #[test]
    fn should_report_empty_when_surface_or_scissor_has_zero_extent() {
        // Arrange
        let rect =
            Rect::from_min_size(Point::new(10.0, 10.0), crate::layout::Size::new(50.0, 50.0));
        let zero_surface = ExternalDrawContext::new(rect, Viewport::new(0, 600, 1.0));
        let zero_rect = ExternalDrawContext::new(
            Rect::from_min_size(Point::ZERO, crate::layout::Size::ZERO),
            Viewport::new(800, 600, 1.0),
        );

        // Assert
        assert!(zero_surface.is_empty());
        assert_eq!(zero_surface.scissor_rect(), (0, 0, 0, 0));
        assert!(zero_rect.is_empty());
    }

    #[test]
    fn should_clamp_negative_logical_origin_to_zero_in_physical_allocation() {
        // Arrange: logical rect starts off-surface.
        let rect = Rect::from_min_size(
            Point::new(-10.0, -5.0),
            crate::layout::Size::new(40.0, 30.0),
        );
        let context = ExternalDrawContext::new(rect, Viewport::new(800, 600, 1.0));

        // Act
        let (origin_x, origin_y, width, height) = context.physical_allocation();

        // Assert: allocation and draw scissor share the visible surface intersection.
        assert_eq!((origin_x, origin_y), (0.0, 0.0));
        assert_eq!((width, height), (30, 25));
        assert_eq!(context.scissor_rect(), (0, 0, 30, 25));
    }

    #[test]
    fn physical_allocation_matches_visible_scissor_at_surface_edges() {
        let partial = ExternalDrawContext::new(
            Rect::from_min_size(
                Point::new(75.25, 45.25),
                crate::layout::Size::new(30.0, 20.0),
            ),
            Viewport::new(100, 60, 1.0),
        );
        assert_eq!(partial.physical_allocation(), (75.0, 45.0, 25, 15));
        assert_eq!(partial.scissor_rect(), (75, 45, 25, 15));

        let scaled = ExternalDrawContext::new(
            Rect::from_min_size(
                Point::new(35.25, 20.25),
                crate::layout::Size::new(30.0, 20.0),
            ),
            Viewport::new(100, 60, 2.0),
        );
        assert_eq!(scaled.physical_allocation(), (70.0, 40.0, 30, 20));

        let outside = ExternalDrawContext::new(
            Rect::from_min_size(
                Point::new(110.0, 10.0),
                crate::layout::Size::new(30.0, 20.0),
            ),
            Viewport::new(100, 60, 1.0),
        );
        assert_eq!(outside.physical_allocation(), (100.0, 10.0, 0, 20));
        assert!(outside.is_empty());
    }

    #[test]
    fn should_round_fractional_logical_rect_outward_to_physical_pixels() {
        // Arrange: fractional dp edges must floor origin and ceil extent.
        let rect = Rect::from_min_size(
            Point::new(10.25, 5.75),
            crate::layout::Size::new(20.5, 15.25),
        );
        let context = ExternalDrawContext::new(rect, Viewport::new(800, 600, 2.0));

        // Act
        let (origin_x, origin_y, width, height) = context.physical_allocation();
        let scissor = context.scissor_rect();

        // Assert: physical left/top floor, right/bottom ceil.
        // 10.25×2=20.5→20, 5.75×2=11.5→11; 30.75×2=61.5→62, 21×2=42→42
        assert_eq!((origin_x, origin_y), (20.0, 11.0));
        assert_eq!((width, height), (42, 31));
        assert_eq!(scissor, (20, 11, 42, 31));
    }

    #[test]
    fn should_compute_scissor_at_2x_scale_within_surface() {
        // Arrange
        let rect = Rect::from_min_size(
            Point::new(100.0, 50.0),
            crate::layout::Size::new(200.0, 100.0),
        );
        let context = ExternalDrawContext::new(rect, Viewport::new(800, 600, 2.0));

        // Act
        let scissor = context.scissor_rect();

        // Assert
        assert_eq!(scissor, (200, 100, 400, 200));
        assert!(!context.is_empty());
    }

    #[test]
    fn should_report_no_redraw_and_no_deadline_when_schedule_demand_is_empty() {
        // Arrange / Act
        let empty = ExternalScheduleDemand::empty();

        // Assert
        assert_eq!(empty, ExternalScheduleDemand::default());
        assert!(!empty.redraw_now);
        assert!(empty.deadline.is_none());
        assert!(empty.ordinary_present_eligible);
    }

    #[test]
    fn should_preserve_redraw_and_deadline_fields_when_schedule_demand_is_constructed() {
        // Arrange
        let deadline = std::time::Instant::now();

        // Act
        let demand = ExternalScheduleDemand {
            redraw_now: true,
            deadline: Some(deadline),
            ..ExternalScheduleDemand::empty()
        };

        // Assert
        assert!(demand.redraw_now);
        assert_eq!(demand.deadline, Some(deadline));
        assert!(demand.ordinary_present_eligible);
        assert_ne!(demand, ExternalScheduleDemand::empty());
    }

    #[test]
    fn should_preserve_deferred_eligibility_when_schedule_demand_is_constructed() {
        // Arrange
        let deadline = std::time::Instant::now();

        // Act
        let demand = ExternalScheduleDemand {
            redraw_now: true,
            deadline: Some(deadline),
            ordinary_present_eligible: false,
        };

        // Assert
        assert!(demand.redraw_now);
        assert_eq!(demand.deadline, Some(deadline));
        assert!(!demand.ordinary_present_eligible);
        assert_ne!(demand, ExternalScheduleDemand::empty());
    }

    #[test]
    fn should_select_live_when_eligible_or_commit() {
        assert_eq!(
            ExternalDrawMode::from_eligibility(true, false),
            ExternalDrawMode::Live
        );
        assert_eq!(
            ExternalDrawMode::from_eligibility(false, true),
            ExternalDrawMode::Live
        );
        assert_eq!(
            ExternalDrawMode::from_eligibility(true, true),
            ExternalDrawMode::Live
        );
    }

    #[test]
    fn should_select_retain_when_ineligible_without_commit() {
        assert_eq!(
            ExternalDrawMode::from_eligibility(false, false),
            ExternalDrawMode::Retain
        );
        assert_ne!(ExternalDrawMode::Live, ExternalDrawMode::Retain);
    }

    #[test]
    fn should_convert_srgb_and_srgb_u8_to_linear_light_preserving_alpha() {
        assert_eq!(
            Color::from_srgb(0.0, 0.0, 0.0, 0.25),
            Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.25
            }
        );
        assert_eq!(
            Color::from_srgb(1.0, 1.0, 1.0, 0.5),
            Color {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.5
            }
        );
        let mid = Color::from_srgb(0.5, 0.03, 0.8, 0.4);
        assert!((mid.r - 0.214_041_14).abs() < 1e-5);
        assert!((mid.g - (0.03 / 12.92)).abs() < 1e-6);
        assert!((mid.b - 0.603_827_36).abs() < 1e-5);
        assert_eq!(mid.a, 0.4);

        let u8_black = Color::from_srgb_u8(0, 0, 0, 255);
        assert_eq!(u8_black, Color::BLACK);
        let u8_white = Color::from_srgb_u8(255, 255, 255, 0);
        assert_eq!(
            u8_white,
            Color {
                a: 0.0,
                ..Color::WHITE
            }
        );
        let u8_mid = Color::from_srgb_u8(128, 64, 192, 128);
        assert!((u8_mid.r - ((128.0_f32 / 255.0 + 0.055) / 1.055).powf(2.4)).abs() < 1e-6);
        assert!((u8_mid.a - (128.0 / 255.0)).abs() < 1e-6);
    }
}
