//! Product appearance recipes. Generic paint/filter mechanisms live in harbor-widget.
pub(crate) mod design_system;
use design_system::ProductTokens;
use harbor_app::workspace::{ResolvedAppearance, ResolvedAppearancePreset};
use harbor_widget::{
    BackdropFilter, BackdropMaterial, BackdropRim, BackdropTone, Border, BorderRadius,
    BoxDecoration, BoxShadow, BuildCx, ChildConstructionError, Children, ClipBehavior, Color,
    Component, ComponentExt as _, ControlBackdrop, ControlStyle, DecoratedBox, EdgeRefraction,
    GlassSpec, GradientStop, Insets, InteractionState, LinearGradient, ModalOverlay, Padding,
    Paint, Point, SingleChild, TooltipStyle, View, WithChildren,
};

fn scale_paint_alpha(paint: Paint, scale: f32) -> Paint {
    let s = scale.clamp(0.0, 1.0);
    match paint {
        Paint::Solid(mut color) => {
            color.a *= s;
            Paint::Solid(color)
        }
        Paint::LinearGradient(gradient) => {
            let stops: Vec<GradientStop> = gradient
                .stops()
                .iter()
                .map(|stop| {
                    let mut color = stop.color();
                    color.a *= s;
                    GradientStop::new(stop.offset(), color)
                })
                .collect();
            LinearGradient::new(gradient.start(), gradient.end(), &stops)
                .map(Paint::LinearGradient)
                .unwrap_or(paint)
        }
    }
}

/// Adapts translucent floating overlay appearance (`CommandPalette`, `SearchBar`)
/// to the terminal background luminance behind them so foreground text never
/// paints dark ink onto dark-terminal glass (or vice versa). Opaque/HighContrast/WARP
/// modes always keep the configured preset unchanged.
pub(crate) fn terminal_overlay_appearance(
    appearance: ResolvedAppearance,
    terminal_bg: harbor_config::Rgba,
) -> ResolvedAppearance {
    if appearance.opaque_surfaces() {
        return appearance;
    }
    let [r, g, b, _] = terminal_bg.components();
    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    match appearance.preset {
        ResolvedAppearancePreset::Light if luma < 0.35 => ResolvedAppearance {
            preset: ResolvedAppearancePreset::Dark,
            ..appearance
        },
        ResolvedAppearancePreset::Dark if luma > 0.65 => ResolvedAppearance {
            preset: ResolvedAppearancePreset::Light,
            ..appearance
        },
        _ => appearance,
    }
}

/// Transparent overlay controls share the search panel's hover/press feedback.
pub(crate) fn glass_icon_button_style(cx: &BuildCx) -> ControlStyle {
    let mut style = cx.theme().icon_button.clone();
    style.min_height = 32.0;
    style.icon_size = 18.0;
    style.horizontal_padding = 7.0;
    style.border_width = 0.0;
    for colors in [
        &mut style.normal,
        &mut style.hovered,
        &mut style.pressed,
        &mut style.selected,
        &mut style.disabled,
    ] {
        colors.background = Color::TRANSPARENT;
    }
    style.normal.foreground.a *= 0.78;
    style.hovered.foreground.a = style.hovered.foreground.a.max(0.92);
    style.pressed.foreground.a *= 0.5;
    style
}

/// Icon-button style for floating popups (search, palette, quick save) with
/// full-hitbox flat translucent hover and pressed feedback (no nested glass).
pub(crate) fn popup_icon_button_style(
    cx: &BuildCx,
    appearance: ResolvedAppearance,
) -> ControlStyle {
    let tokens = ProductTokens::resolve(appearance);
    let mut style = glass_icon_button_style(cx);
    style.radius = 12.0;
    style.normal.foreground = Color {
        a: tokens.foreground.a * 0.78,
        ..tokens.foreground
    };
    style.hovered.foreground = Color {
        a: tokens.foreground.a.max(0.92),
        ..tokens.foreground
    };
    style.pressed.foreground = Color {
        a: tokens.foreground.a * 0.5,
        ..tokens.foreground
    };
    style.selected.foreground = tokens.foreground;
    style.disabled.foreground = tokens.muted;
    style.focus_ring = tokens.focus_ring;
    style.normal_backdrop = None;
    style.selected_backdrop = None;
    style.hovered_backdrop = None;
    style.pressed_backdrop = None;

    let apply_state = |interaction: InteractionState| {
        GlassAppearance::command_palette_row_for(
            appearance,
            style.normal.foreground,
            InteractionState {
                selected: true,
                ..interaction
            },
        )
        .map(|row| match row.panel_fill {
            Paint::Solid(color) => color,
            _ => Color::TRANSPARENT,
        })
    };

    if let Some(fill) = apply_state(InteractionState {
        selected: true,
        ..Default::default()
    }) {
        style.selected.background = fill;
    }
    if let Some(fill) = apply_state(InteractionState {
        hovered: true,
        ..Default::default()
    }) {
        style.hovered.background = fill;
    }
    if let Some(fill) = apply_state(InteractionState {
        hovered: true,
        pressed: true,
        ..Default::default()
    }) {
        style.pressed.background = fill;
    }
    style
}

/// Compact icon-button style dedicated to the session search bar.
/// Uses `28x28` hit targets, `15px` icons, `7px` corners matching the input field,
/// and an accent-tinted liquid-glass pill for active toggles (`Aa`, `.*`, non-default scope).
pub(crate) fn search_icon_button_style(
    cx: &BuildCx,
    appearance: ResolvedAppearance,
) -> ControlStyle {
    let tokens = ProductTokens::resolve(appearance);
    let mut style = popup_icon_button_style(cx, appearance);
    style.min_height = 28.0;
    style.icon_size = 15.0;
    style.horizontal_padding = 6.5;
    style.radius = design_system::INPUT_RADIUS;
    style.border_width = 1.0;
    style.normal.border = Color::TRANSPARENT;
    style.hovered.border = Color::TRANSPARENT;
    style.pressed.border = Color::TRANSPARENT;
    style.disabled.border = Color::TRANSPARENT;
    if appearance.preset == ResolvedAppearancePreset::HighContrast {
        style.selected_backdrop = None;
        style.selected.background = tokens.accent;
        style.selected.foreground = Color::WHITE;
        style.selected.border = tokens.border_strong;
    } else {
        style.selected.background = Color {
            a: 0.20,
            ..tokens.accent
        };
        style.selected.foreground = tokens.accent;
        style.selected.border = Color {
            a: 0.36,
            ..tokens.accent
        };
    }
    style
}

/// Shared application material settings. Consumers override only what differs via
/// struct update syntax; filtering, decoration and clipping stay composed together.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlassAppearance {
    pub blur_sigma: f32,
    pub refraction: EdgeRefraction,
    pub material: Option<BackdropMaterial>,
    /// Native iOS 27 Liquid Glass specification backed by the shared Mipmap blur pyramid.
    /// When `Some`, `GlassPanel` emits `BackdropFilter::glass(spec)` instead of legacy blur.
    pub glass_spec: Option<GlassSpec>,
    pub radius: BorderRadius,
    pub content_clip: ClipBehavior,
    pub panel_fill: Paint,
    pub panel_border: Border,
    pub input_fill: Color,
    pub input_border: Option<Border>,
    pub input_radius: BorderRadius,
}

impl Default for GlassAppearance {
    fn default() -> Self {
        // Subtle optical veil keeping backdrop colors luminous and light text crisp.
        let surface = LinearGradient::new(
            Point::ZERO,
            Point::new(0.0, 1.0),
            &[
                GradientStop::new(
                    0.0,
                    Color {
                        a: 0.04,
                        ..Color::BLACK
                    },
                ),
                GradientStop::new(
                    0.5,
                    Color {
                        a: 0.06,
                        ..Color::BLACK
                    },
                ),
                GradientStop::new(
                    1.0,
                    Color {
                        a: 0.05,
                        ..Color::BLACK
                    },
                ),
            ],
        )
        .unwrap();
        Self {
            blur_sigma: 8.0,
            refraction: EdgeRefraction::new(12.0, 10.0).unwrap(),
            glass_spec: None,
            radius: BorderRadius::all(12.0).unwrap(),
            content_clip: ClipBehavior::AntiAlias,
            panel_fill: surface.into(),
            // The shader now paints the geometric rim; don't double it with a border.
            panel_border: Border::all(Color::TRANSPARENT, 0.0).unwrap(),
            // Adapt the reference dark Regular tone toward identity to retain the
            // existing faint/translucent panels. All three consumers share this.
            material: Some(
                BackdropMaterial::new(
                    21.8,
                    -0.25,
                    BackdropTone {
                        offset: 0.105 * 0.35,
                        slope: 1.0 + (0.83 - 1.0) * 0.35,
                        quadratic: -0.2091 * 0.35,
                        saturation: 1.0648,
                    },
                    BackdropRim {
                        highlight: 0.30,
                        shade: 0.22,
                    },
                )
                .unwrap(),
            ),
            input_fill: Color {
                a: 0.07,
                ..Color::BLACK
            },
            input_border: None,
            input_radius: BorderRadius::all(7.0).unwrap(),
        }
    }
}

impl GlassAppearance {
    pub fn for_appearance(appearance: ResolvedAppearance, command_palette_style: bool) -> Self {
        let tokens = ProductTokens::resolve(appearance);
        if appearance.opaque_surfaces() {
            let panel_border = Border::all(
                if appearance.preset == ResolvedAppearancePreset::HighContrast {
                    tokens.border_strong
                } else {
                    tokens.border_subtle
                },
                if appearance.preset == ResolvedAppearancePreset::HighContrast {
                    2.0
                } else {
                    1.0
                },
            )
            .expect("valid opaque panel border");
            return Self {
                blur_sigma: 0.0,
                refraction: EdgeRefraction::default(),
                material: None,
                glass_spec: None,
                radius: BorderRadius::all(design_system::PANEL_RADIUS).unwrap(),
                content_clip: ClipBehavior::AntiAlias,
                panel_fill: Paint::Solid(if command_palette_style {
                    tokens.surface_elevated
                } else {
                    tokens.surface_opaque_base
                }),
                panel_border,
                input_fill: tokens.input_fill,
                input_border: tokens.input_border,
                input_radius: BorderRadius::all(design_system::INPUT_RADIUS).unwrap(),
            };
        }

        let is_light = appearance.preset == ResolvedAppearancePreset::Light;
        let is_dark = !is_light;
        Self {
            blur_sigma: 0.0,
            refraction: EdgeRefraction::default(),
            material: None,
            glass_spec: Some(GlassSpec::regular(is_dark)),
            radius: BorderRadius::all(design_system::PANEL_RADIUS).unwrap(),
            content_clip: ClipBehavior::AntiAlias,
            panel_fill: Paint::Solid(Color::TRANSPARENT),
            panel_border: Border::all(Color::TRANSPARENT, 0.0).unwrap(),
            input_fill: if command_palette_style || is_light {
                tokens.input_fill
            } else {
                Self::default().input_fill
            },
            input_border: if command_palette_style {
                tokens.input_border
            } else if is_light {
                Some(
                    Border::all(tokens.border_subtle, 1.0)
                        .expect("valid light search input border"),
                )
            } else {
                None
            },
            input_radius: BorderRadius::all(design_system::INPUT_RADIUS).unwrap(),
        }
    }

    pub fn broadcast_pill_for(appearance: ResolvedAppearance) -> Self {
        let tokens = ProductTokens::resolve(appearance);
        let base = Self::for_appearance(appearance, false);
        let radius = BorderRadius::all(18.0).unwrap();
        if appearance.opaque_surfaces() {
            return Self {
                blur_sigma: 0.0,
                refraction: EdgeRefraction::default(),
                material: None,
                glass_spec: None,
                radius,
                panel_fill: Paint::Solid(tokens.surface_elevated),
                panel_border: Border::all(
                    tokens.warning,
                    if appearance.preset == ResolvedAppearancePreset::HighContrast {
                        2.0
                    } else {
                        1.5
                    },
                )
                .expect("valid opaque broadcast pill border"),
                ..base
            };
        }

        let is_dark = appearance.preset != ResolvedAppearancePreset::Light;
        let tint = Color {
            a: if is_dark { 0.16 } else { 0.24 },
            ..tokens.warning
        };
        Self {
            radius,
            glass_spec: Some(GlassSpec::regular(is_dark).tint(Some(tint))),
            panel_fill: Paint::Solid(Color::TRANSPARENT),
            panel_border: Border::all(Color::TRANSPARENT, 0.0).unwrap(),
            ..base
        }
    }

    /// Liquid-glass surface shared by floating Tab Rail overlays (`CompactFlyout`
    /// and `HiddenPopover`), or opaque solid fallback when disabled.
    pub fn floating_rail_for(appearance: ResolvedAppearance) -> Self {
        Self::for_appearance(appearance, false)
    }

    /// Liquid-glass surface for per-pane hover pills and the maximized status pill.
    pub fn pane_pill_for(appearance: ResolvedAppearance) -> Self {
        let mut surface = Self::for_appearance(appearance, false);
        surface.radius = BorderRadius::all(14.0).unwrap();
        surface
    }

    /// Subtle resting translucent top-center glass bar shown on panes in multi-pane tabs.
    pub fn pane_indicator_bar_for(appearance: ResolvedAppearance) -> Self {
        let mut surface = Self::hidden_rail_button_for(appearance, 0.85);
        surface.radius = BorderRadius::all(3.5).unwrap();
        surface
    }

    /// Floating `Hidden` rail button interpolating between active glass and idle ghost.
    pub fn hidden_rail_button_for(appearance: ResolvedAppearance, ghost_progress: f32) -> Self {
        let mut surface = Self::for_appearance(appearance, false);
        let ghost = ghost_progress.clamp(0.0, 1.0);
        if appearance.opaque_surfaces() {
            if appearance.preset != ResolvedAppearancePreset::HighContrast && ghost > 0.0 {
                surface.panel_fill = scale_paint_alpha(surface.panel_fill, 1.0 - ghost * 0.35);
                let border_paint =
                    scale_paint_alpha(surface.panel_border.paint(), 1.0 - ghost * 0.30);
                if let Ok(border) = Border::with_paint(border_paint, surface.panel_border.width()) {
                    surface.panel_border = border;
                }
            }
        } else if ghost > 0.0 {
            let is_dark = appearance.preset != ResolvedAppearancePreset::Light;
            surface.glass_spec = Some(if ghost > 0.5 {
                GlassSpec::clear(is_dark)
            } else {
                GlassSpec::regular(is_dark)
            });
        }
        surface
    }

    #[cfg(test)]
    pub fn command_palette() -> Self {
        Self {
            // The larger palette needs a stronger inset editor surface. A fine
            // outline keeps it identifiable even over a uniformly dark backdrop.
            input_fill: Color {
                a: 0.24,
                ..Color::BLACK
            },
            input_border: Some(
                Border::all(
                    Color {
                        a: 0.18,
                        ..Color::WHITE
                    },
                    1.0,
                )
                .unwrap(),
            ),
            ..Self::default()
        }
    }

    /// Row-local glass, lighter than the panel and absent on idle suggestions.
    #[cfg(test)]
    pub fn command_palette_row(foreground: Color, state: InteractionState) -> Option<Self> {
        Self::command_palette_row_for(ResolvedAppearance::default(), foreground, state)
    }

    /// Row-local surface treatment for both translucent glass and opaque/high-contrast modes.
    pub fn command_palette_row_for(
        appearance: ResolvedAppearance,
        foreground: Color,
        state: InteractionState,
    ) -> Option<Self> {
        let tokens = ProductTokens::resolve(appearance);
        if appearance.opaque_surfaces() {
            let is_hc = appearance.preset == ResolvedAppearancePreset::HighContrast;
            let (fill, border) = if !state.disabled && state.pressed {
                (
                    if is_hc {
                        Color {
                            r: 0.08,
                            g: 0.38,
                            b: 0.78,
                            a: 1.0,
                        }
                    } else {
                        Color {
                            a: 0.18,
                            ..tokens.accent
                        }
                    },
                    tokens.border_strong,
                )
            } else if state.selected {
                (
                    if is_hc {
                        tokens.accent
                    } else {
                        Color {
                            a: if !state.disabled && state.hovered {
                                0.22
                            } else {
                                0.16
                            },
                            ..tokens.accent
                        }
                    },
                    tokens.border_strong,
                )
            } else if !state.disabled && state.hovered {
                (
                    if is_hc {
                        Color {
                            r: 0.06,
                            g: 0.06,
                            b: 0.06,
                            a: 1.0,
                        }
                    } else {
                        Color {
                            a: 0.10,
                            ..foreground
                        }
                    },
                    tokens.border_subtle,
                )
            } else {
                return None;
            };
            return Some(Self {
                blur_sigma: 0.0,
                refraction: EdgeRefraction::default(),
                material: None,
                radius: BorderRadius::all(design_system::PANEL_RADIUS).unwrap(),
                content_clip: ClipBehavior::None,
                panel_fill: Paint::Solid(fill),
                panel_border: Border::all(border, if is_hc { 1.5 } else { 1.0 }).unwrap(),
                ..Self::for_appearance(appearance, true)
            });
        }

        let is_light = appearance.preset == ResolvedAppearancePreset::Light;
        let alpha = if !state.disabled && state.pressed {
            if is_light { 0.18 } else { 0.14 }
        } else if state.selected {
            if !state.disabled && state.hovered {
                if is_light { 0.15 } else { 0.12 }
            } else if is_light {
                0.12
            } else {
                0.10
            }
        } else if !state.disabled && state.hovered {
            if is_light { 0.09 } else { 0.06 }
        } else {
            return None;
        };
        let row_tint = if is_light && state.selected {
            tokens.accent
        } else {
            foreground
        };
        Some(Self {
            blur_sigma: 0.0,
            refraction: EdgeRefraction::default(),
            material: None,
            glass_spec: None,
            radius: BorderRadius::all(design_system::PANEL_RADIUS).unwrap(),
            // Row content is inset and already scroll-clipped. Another rounded
            // child mask would consume a third exact clip slot and cut keycaps.
            content_clip: ClipBehavior::None,
            panel_fill: Paint::Solid(Color {
                a: alpha,
                ..row_tint
            }),
            panel_border: Border::all(Color::TRANSPARENT, 0.0).unwrap(),
            ..Self::for_appearance(appearance, true)
        })
    }

    /// Shared Liquid Glass / opaque fallback recipe for hover tooltips.
    pub fn tooltip_for(appearance: ResolvedAppearance) -> TooltipStyle {
        let tokens = ProductTokens::resolve(appearance);
        // Windows UI fonts carry slightly more internal leading above cap/x-height
        // than below the baseline, so keep top padding 2dp tighter than bottom for
        // optical vertical centering.
        let padding = Insets {
            top: 4.0,
            right: 10.0,
            bottom: 6.0,
            left: 10.0,
        };
        let radius = design_system::TOOLTIP_RADIUS;

        if appearance.opaque_surfaces() {
            let is_hc = appearance.preset == ResolvedAppearancePreset::HighContrast;
            let border = Border::all(
                if is_hc {
                    tokens.border_strong
                } else {
                    tokens.border_subtle
                },
                if is_hc { 2.0 } else { 1.0 },
            )
            .expect("valid opaque tooltip border");
            let shadow = (!is_hc).then(|| {
                BoxShadow::new()
                    .try_color(Color {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.24,
                    })
                    .unwrap()
                    .try_offset(Point::new(0.0, 4.0))
                    .unwrap()
                    .try_blur_radius(10.0)
                    .unwrap()
            });
            return TooltipStyle {
                foreground: tokens.foreground,
                background: Paint::Solid(tokens.surface_elevated),
                border,
                radius,
                padding,
                shadow,
                backdrop: None,
            };
        }

        let is_dark = appearance.preset != ResolvedAppearancePreset::Light;
        TooltipStyle {
            foreground: tokens.foreground,
            background: Paint::Solid(Color::TRANSPARENT),
            border: Border::all(Color::TRANSPARENT, 0.0).expect("valid glass tooltip border"),
            radius,
            padding,
            shadow: None,
            backdrop: Some(ControlBackdrop::glass(GlassSpec::regular(is_dark))),
        }
    }

    pub fn input(&self) -> BoxDecoration {
        let mut decoration = BoxDecoration::new()
            .try_color(self.input_fill)
            .unwrap()
            .border_radius(self.input_radius);
        if let Some(border) = self.input_border {
            decoration = decoration.border(border);
        }
        decoration
    }

    /// Keep real background filtering inseparable from the translucent panel
    /// recipe. The consumer supplies layout/content, which remain sharp.
    #[cfg(test)]
    pub fn panel(&self, cx: &mut BuildCx, child: View) -> View {
        GlassPanel {
            appearance: *self,
            padding: None,
            child: Some(child),
        }
        .build(cx)
    }

    /// Declarative `WithChildren` glass panel for `harbor_widget::view!` trees.
    pub fn glass_panel(self) -> GlassPanel {
        GlassPanel {
            appearance: self,
            padding: None,
            child: None,
        }
    }
}

/// Composable glass surface pairing backdrop blur/refraction with box decoration.
#[derive(Clone)]
pub(crate) struct GlassPanel {
    appearance: GlassAppearance,
    padding: Option<Insets>,
    child: Option<View>,
}

impl GlassPanel {
    pub(crate) fn padding(mut self, insets: Insets) -> Self {
        self.padding = Some(insets);
        self
    }

    pub(crate) fn padding_all(self, value: f32) -> Self {
        self.padding(Insets::all(value))
    }

    pub(crate) fn padding_symmetric(self, horizontal: f32, vertical: f32) -> Self {
        self.padding(Insets::symmetric(horizontal, vertical))
    }
}

impl Component for GlassPanel {
    fn build(&self, cx: &mut BuildCx) -> View {
        let decoration = BoxDecoration::new()
            .try_paint(self.appearance.panel_fill)
            .unwrap()
            .border(self.appearance.panel_border)
            .border_radius(self.appearance.radius);
        let mut card = DecoratedBox::new(decoration).clip_behavior(self.appearance.content_clip);
        if let Some(child) = &self.child {
            card = match self.padding {
                Some(insets) => card.child(
                    Padding::new(insets)
                        .expect("valid glass panel padding")
                        .child(child.clone()),
                ),
                None => card.child(child.clone()),
            };
        }
        if let Some(spec) = self.appearance.glass_spec {
            return BackdropFilter::glass(spec)
                .border_radius(self.appearance.radius)
                .child(card)
                .build(cx);
        }
        if self.appearance.blur_sigma <= 0.0 && self.appearance.material.is_none() {
            return card.build(cx);
        }
        BackdropFilter::new(self.appearance.blur_sigma)
            .unwrap()
            .border_radius(self.appearance.radius)
            .edge_refraction(self.appearance.refraction)
            .material(self.appearance.material)
            .child(card)
            .build(cx)
    }
}

impl WithChildren for GlassPanel {
    type Capability = SingleChild;

    fn with_children(mut self, children: Children) -> Result<Self, ChildConstructionError> {
        children.into_single("GlassPanel", &mut self.child)?;
        Ok(self)
    }
}

/// Shared centered modal glass/opaque dialog shell (`ModalOverlay` + `GlassPanel` + `Padding`).
pub(crate) fn modal_dialog_with_appearance(
    key: impl Into<String>,
    max_width: f32,
    max_height: Option<f32>,
    vertical_padding: f32,
    appearance: ResolvedAppearance,
    content: View,
) -> View {
    let mut overlay = ModalOverlay::new().max_width(max_width);
    if let Some(max_height) = max_height {
        overlay = overlay.max_height(max_height);
    }
    let surface = GlassAppearance::for_appearance(appearance, true);
    harbor_widget::view! {
        overlay.keyed(key.into())
            => surface
                .glass_panel()
                .padding_symmetric(design_system::PANEL_PADDING, vertical_padding)
            => content;
    }
}

/// Product appearance for the main Harbor terminal.
pub struct TerminalDecorationPreset;

impl TerminalDecorationPreset {
    pub fn decoration() -> BoxDecoration {
        Self::decoration_for(ResolvedAppearance::default())
    }

    pub fn decoration_for(appearance: ResolvedAppearance) -> BoxDecoration {
        let tokens = ProductTokens::resolve(appearance);
        let radius = BorderRadius::all(design_system::TERMINAL_RADIUS)
            .expect("product radius is finite and non-negative");
        let mut decoration = BoxDecoration::new().border_radius(radius);
        if appearance.preset == ResolvedAppearancePreset::HighContrast {
            decoration = decoration.border(
                Border::all(tokens.border_subtle, 1.0)
                    .expect("high-contrast terminal border is valid"),
            );
        } else if tokens.terminal_shadow.a > 0.0 {
            let shadow = BoxShadow::new()
                .try_color(tokens.terminal_shadow)
                .expect("product shadow color is finite")
                .try_offset(Point::new(0.0, 1.0))
                .expect("product shadow offset is finite")
                .try_blur_radius(1.0)
                .expect("product shadow blur is finite and non-negative");
            decoration = decoration.shadow(shadow);
        }
        decoration
    }

    pub fn container() -> DecoratedBox {
        Self::container_for(ResolvedAppearance::default())
    }

    pub fn container_for(appearance: ResolvedAppearance) -> DecoratedBox {
        DecoratedBox::new(Self::decoration_for(appearance)).clip_behavior(ClipBehavior::AntiAlias)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harbor_widget::{
        ConstrainedBox, renderer::Viewport, runtime::Runtime, scene::primitive::Primitive,
    };
    use std::time::Instant;

    #[test]
    fn named_material_migration_preserves_panel_and_row_recipes() {
        let shared = GlassAppearance::default();
        let material = shared.material.unwrap();
        assert_eq!(shared.blur_sigma, 8.0);
        assert_eq!(shared.refraction, EdgeRefraction::new(12.0, 10.0).unwrap());
        assert_eq!(material.frost(), [21.8, -0.25]);
        assert_eq!(
            material.tone(),
            [
                0.105 * 0.35,
                1.0 + (0.83 - 1.0) * 0.35,
                -0.2091 * 0.35,
                1.0648,
            ]
        );
        assert_eq!(material.rim(), [0.30, 0.22]);
        assert_eq!(GlassAppearance::command_palette().material, shared.material);
        for state in [
            InteractionState {
                hovered: true,
                ..Default::default()
            },
            InteractionState {
                pressed: true,
                ..Default::default()
            },
            InteractionState {
                selected: true,
                ..Default::default()
            },
        ] {
            let row = GlassAppearance::command_palette_row(Color::WHITE, state).unwrap();
            assert_eq!(row.blur_sigma, 0.0);
            assert!(row.material.is_none());
            assert!(row.glass_spec.is_none());
            assert!(matches!(
                row.panel_fill,
                Paint::Solid(color) if color.a > 0.0 && color.a < 0.25
            ));
        }
        assert!(GlassAppearance::command_palette_row(Color::WHITE, Default::default()).is_none());
    }

    #[test]
    fn tooltip_for_uses_native_glass_in_translucent_and_opaque_fallback_when_disabled() {
        for preset in [
            ResolvedAppearancePreset::Dark,
            ResolvedAppearancePreset::Light,
        ] {
            let appearance = ResolvedAppearance {
                preset,
                ..ResolvedAppearance::default()
            };
            let style = GlassAppearance::tooltip_for(appearance);
            let is_dark = preset != ResolvedAppearancePreset::Light;
            assert_eq!(
                style.backdrop,
                Some(ControlBackdrop::glass(GlassSpec::regular(is_dark)))
            );
            assert_eq!(style.background, Paint::Solid(Color::TRANSPARENT));
            assert_eq!(style.border.width(), 0.0);
            assert!(style.shadow.is_none());
        }

        for appearance in [
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::Dark,
                reduced_transparency: true,
                ..ResolvedAppearance::default()
            },
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::Dark,
                software_renderer: true,
                ..ResolvedAppearance::default()
            },
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::HighContrast,
                ..ResolvedAppearance::default()
            },
        ] {
            let style = GlassAppearance::tooltip_for(appearance);
            assert!(style.backdrop.is_none());
            assert!(matches!(style.background, Paint::Solid(c) if c.a == 1.0));
        }
    }

    #[test]
    fn palette_overrides_only_the_editor_surface() {
        let shared = GlassAppearance::default();
        let palette = GlassAppearance::command_palette();
        assert_eq!(
            GlassAppearance {
                input_fill: shared.input_fill,
                input_border: shared.input_border,
                ..palette
            },
            shared
        );
        assert_eq!(palette.input().color(), Some(palette.input_fill));
        assert_eq!(palette.input().border_value(), palette.input_border);
        assert_eq!(
            palette.input().border_radius_value(),
            Some(shared.input_radius)
        );
        assert_eq!(
            GlassAppearance::default(),
            shared,
            "local overrides do not mutate defaults"
        );
    }

    #[test]
    fn local_settings_reach_the_composed_filter_and_decoration() {
        let local = GlassAppearance {
            blur_sigma: 4.0,
            refraction: EdgeRefraction::default(),
            material: None,
            radius: BorderRadius::all(20.0).unwrap(),
            panel_fill: Paint::Solid(Color {
                a: 0.2,
                ..Color::BLACK
            }),
            panel_border: Border::all(Color::WHITE, 2.0).unwrap(),
            ..GlassAppearance::default()
        };
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(200, 100, 1.0));
        runtime.set_root(move |cx: &mut BuildCx| {
            let child = ConstrainedBox::new()
                .min_width(200.0)
                .min_height(100.0)
                .build(cx);
            local.panel(cx, child)
        });
        runtime.update(Instant::now());
        let items = &runtime.pending_delta().unwrap().added;
        assert!(items.iter().any(|item| matches!(
            item.primitive,
            Primitive::Backdrop {
                sigma: 4.0,
                corner_radii: [20.0, 20.0, 20.0, 20.0],
                material: None,
                ..
            }
        )));
        assert!(items.iter().any(|item| matches!(item.primitive,
            Primitive::Quad { paint, corner_radii, .. }
                if paint == local.panel_fill && corner_radii == [20.0; 4])));
        assert!(items.iter().any(|item| matches!(item.primitive,
            Primitive::Border { paint: Paint::Solid(Color::WHITE), width: 2.0, corner_radii, .. }
                if corner_radii == [20.0; 4])));
    }

    #[test]
    fn glass_panel_in_view_macro_emits_same_filter_and_decoration() {
        let local = GlassAppearance {
            blur_sigma: 4.0,
            refraction: EdgeRefraction::default(),
            material: None,
            radius: BorderRadius::all(20.0).unwrap(),
            panel_fill: Paint::Solid(Color {
                a: 0.2,
                ..Color::BLACK
            }),
            panel_border: Border::all(Color::WHITE, 2.0).unwrap(),
            ..GlassAppearance::default()
        };
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(200, 100, 1.0));
        runtime.set_root(move |_cx: &mut BuildCx| {
            harbor_widget::view! {
                local.glass_panel() => {
                    ConstrainedBox::new().min_width(200.0).min_height(100.0);
                }
            }
        });
        runtime.update(Instant::now());
        let items = &runtime.pending_delta().unwrap().added;
        assert!(items.iter().any(|item| matches!(
            item.primitive,
            Primitive::Backdrop {
                sigma: 4.0,
                corner_radii: [20.0, 20.0, 20.0, 20.0],
                material: None,
                ..
            }
        )));
        assert!(items.iter().any(|item| matches!(item.primitive,
            Primitive::Quad { paint, corner_radii, .. }
                if paint == local.panel_fill && corner_radii == [20.0; 4])));
        assert!(items.iter().any(|item| matches!(item.primitive,
            Primitive::Border { paint: Paint::Solid(Color::WHITE), width: 2.0, corner_radii, .. }
                if corner_radii == [20.0; 4])));
    }

    #[test]
    fn pane_pill_and_indicator_bar_match_floating_rail_glass_and_opaque_fallbacks() {
        for preset in [
            ResolvedAppearancePreset::Dark,
            ResolvedAppearancePreset::Light,
            ResolvedAppearancePreset::HighContrast,
        ] {
            for reduced_transparency in [false, true] {
                let appearance = ResolvedAppearance {
                    preset,
                    reduced_transparency,
                    ..ResolvedAppearance::default()
                };
                let base = GlassAppearance::for_appearance(appearance, false);
                let pill = GlassAppearance::pane_pill_for(appearance);
                assert_eq!(
                    pill,
                    GlassAppearance {
                        radius: BorderRadius::all(14.0).unwrap(),
                        ..base
                    }
                );

                let bar = GlassAppearance::pane_indicator_bar_for(appearance);
                let expected_bar = GlassAppearance::hidden_rail_button_for(appearance, 0.85);
                assert_eq!(
                    bar,
                    GlassAppearance {
                        radius: BorderRadius::all(3.5).unwrap(),
                        ..expected_bar
                    }
                );
                if appearance.opaque_surfaces() {
                    assert_eq!(bar.blur_sigma, 0.0);
                    assert!(bar.material.is_none());
                    assert!(bar.glass_spec.is_none());
                } else {
                    assert!(bar.glass_spec.is_some());
                }
            }
        }
    }

    #[test]
    fn broadcast_pill_for_enables_blur_in_glass_and_disables_in_opaque() {
        let dark_glass = GlassAppearance::broadcast_pill_for(ResolvedAppearance::default());
        assert!(dark_glass.glass_spec.is_some());
        assert_eq!(dark_glass.radius, BorderRadius::all(18.0).unwrap());

        let light_glass = GlassAppearance::broadcast_pill_for(ResolvedAppearance {
            preset: ResolvedAppearancePreset::Light,
            ..ResolvedAppearance::default()
        });
        assert!(light_glass.glass_spec.is_some());
        assert_eq!(light_glass.radius, BorderRadius::all(18.0).unwrap());

        let opaque = GlassAppearance::broadcast_pill_for(ResolvedAppearance {
            preset: ResolvedAppearancePreset::Dark,
            reduced_transparency: true,
            ..ResolvedAppearance::default()
        });
        assert_eq!(opaque.blur_sigma, 0.0);
        assert!(opaque.material.is_none());
        assert!(opaque.glass_spec.is_none());

        let high_contrast = GlassAppearance::broadcast_pill_for(ResolvedAppearance {
            preset: ResolvedAppearancePreset::HighContrast,
            reduced_transparency: true,
            ..ResolvedAppearance::default()
        });
        assert_eq!(high_contrast.blur_sigma, 0.0);
        assert!(high_contrast.material.is_none());
        assert!(high_contrast.glass_spec.is_none());
        assert_eq!(high_contrast.panel_border.width(), 2.0);
    }

    #[test]
    fn floating_rail_recipes_match_compact_flyout_and_degrade_to_zero_glass_when_opaque() {
        for preset in [
            ResolvedAppearancePreset::Dark,
            ResolvedAppearancePreset::Light,
            ResolvedAppearancePreset::HighContrast,
        ] {
            for (reduced_transparency, software_renderer) in
                [(false, false), (true, false), (false, true)]
            {
                let appearance = ResolvedAppearance {
                    preset,
                    reduced_transparency,
                    software_renderer,
                    ..ResolvedAppearance::default()
                };
                let rail = GlassAppearance::floating_rail_for(appearance);
                assert_eq!(rail, GlassAppearance::for_appearance(appearance, false));
                assert_eq!(
                    rail.radius,
                    BorderRadius::all(design_system::PANEL_RADIUS).unwrap()
                );

                if appearance.opaque_surfaces() {
                    assert_eq!(rail.blur_sigma, 0.0);
                    assert!(rail.material.is_none());
                    assert!(rail.glass_spec.is_none());
                } else {
                    let expected_dark = preset != ResolvedAppearancePreset::Light;
                    assert_eq!(rail.glass_spec, Some(GlassSpec::regular(expected_dark)));
                    assert_eq!(rail.panel_fill, Paint::Solid(Color::TRANSPARENT));
                    assert_eq!(rail.panel_border.width(), 0.0);
                }
            }
        }
    }

    #[test]
    fn terminal_overlay_appearance_adapts_translucent_tone_to_terminal_bg_only() {
        let dark_bg = harbor_config::Rgba::from_rgb8(0x1e, 0x1e, 0x2e);
        let light_bg = harbor_config::Rgba::from_rgb8(0xef, 0xf1, 0xf5);

        let light_over_dark = terminal_overlay_appearance(
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::Light,
                ..ResolvedAppearance::default()
            },
            dark_bg,
        );
        assert_eq!(light_over_dark.preset, ResolvedAppearancePreset::Dark);

        let dark_over_light = terminal_overlay_appearance(
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::Dark,
                ..ResolvedAppearance::default()
            },
            light_bg,
        );
        assert_eq!(dark_over_light.preset, ResolvedAppearancePreset::Light);

        // Opaque / HighContrast / WARP fallbacks preserve the user's preset.
        for opaque in [
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::Light,
                reduced_transparency: true,
                ..ResolvedAppearance::default()
            },
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::Light,
                software_renderer: true,
                ..ResolvedAppearance::default()
            },
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::HighContrast,
                ..ResolvedAppearance::default()
            },
        ] {
            assert_eq!(terminal_overlay_appearance(opaque, dark_bg), opaque);
            assert_eq!(terminal_overlay_appearance(opaque, light_bg), opaque);
        }
    }

    #[test]
    fn search_icon_button_style_uses_adapted_appearance_foreground_over_light_theme() {
        use harbor_widget::{Theme, ThemeProvider};
        use std::cell::RefCell;
        use std::rc::Rc;

        let light_theme = design_system::theme_for(
            &Theme::default(),
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::Light,
                ..ResolvedAppearance::default()
            },
        );
        let captured = Rc::new(RefCell::new(None));
        let out = captured.clone();
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(200, 100, 1.0));
        runtime.set_root(ThemeProvider::new(light_theme).unwrap().child(
            move |cx: &mut BuildCx| {
                let style = search_icon_button_style(
                    cx,
                    ResolvedAppearance {
                        preset: ResolvedAppearancePreset::Dark,
                        ..ResolvedAppearance::default()
                    },
                );
                *out.borrow_mut() = Some(style);
                ConstrainedBox::new().build(cx)
            },
        ));
        runtime.update(Instant::now());
        let style = captured.borrow().clone().expect("captured style");
        assert!(
            style.normal.foreground.r > 0.9,
            "adapted dark search bar must paint white icons even inside a light window theme"
        );
        assert!(
            style.hovered.background.r > 0.9,
            "adapted dark search bar hover fill must stay light-tinted"
        );
    }
}
