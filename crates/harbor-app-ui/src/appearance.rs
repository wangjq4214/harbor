//! Product appearance recipes. Generic paint/filter mechanisms live in harbor-widget.
pub(crate) mod design_system;
use harbor_widget::{
    Align, Alignment2D, BackdropFilter, BackdropMaterial, BackdropRim, BackdropTone, Border,
    BorderRadius, BoxDecoration, BoxShadow, ChildConstructionError, Children, ClipBehavior,
    ComponentExt as _, ConstrainedBox, DecoratedBox, EdgeRefraction, FocusScope, GradientStop,
    Insets, InteractionState, LinearGradient, Padding, Paint, Portal, SingleChild, Stack,
    WithChildren,
    input::{
        event::UiEvent,
        event_ctx::{EventCtx, EventHandled},
    },
    layout::{BoxConstraints, Point, Rect, Size},
    scene::primitive::{Color, Primitive},
    text::TextMetrics,
    view::{BuildCx, Component, PrimitiveLeaf, View},
};

/// Transparent overlay controls share the search panel's hover/press feedback.
pub(crate) fn glass_icon_button_style(cx: &BuildCx) -> harbor_widget::theme::ControlStyle {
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
    style.normal.foreground.a = 0.78;
    style.hovered.foreground.a = 1.0;
    style.pressed.foreground.a = 0.5;
    style
}

/// Shared application material settings. Consumers override only what differs via
/// struct update syntax; filtering, decoration and clipping stay composed together.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlassAppearance {
    pub blur_sigma: f32,
    pub refraction: EdgeRefraction,
    pub material: Option<BackdropMaterial>,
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
        // A faint neutral black veil supports light text without hiding backdrop
        // colors; the lighter top keeps a subtle surface-reflection variation.
        let surface = LinearGradient::new(
            Point::ZERO,
            Point::new(0.0, 1.0),
            &[
                GradientStop::new(
                    0.0,
                    Color {
                        a: 0.06,
                        ..Color::BLACK
                    },
                ),
                GradientStop::new(
                    0.48,
                    Color {
                        a: 0.10,
                        ..Color::BLACK
                    },
                ),
                GradientStop::new(
                    1.0,
                    Color {
                        a: 0.08,
                        ..Color::BLACK
                    },
                ),
            ],
        )
        .unwrap();
        Self {
            blur_sigma: 8.0,
            refraction: EdgeRefraction::new(12.0, 10.0).unwrap(),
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
    pub fn command_palette_row(foreground: Color, state: InteractionState) -> Option<Self> {
        let alpha = if !state.disabled && state.pressed {
            0.14
        } else if state.selected {
            if !state.disabled && state.hovered {
                0.12
            } else {
                0.10
            }
        } else if !state.disabled && state.hovered {
            0.06
        } else {
            return None;
        };
        Some(Self {
            blur_sigma: 2.0,
            refraction: EdgeRefraction::new(6.0, 2.0).unwrap(),
            material: Some(
                BackdropMaterial::new(
                    4.0,
                    -0.1,
                    BackdropTone {
                        offset: 0.0,
                        slope: 1.0,
                        quadratic: 0.0,
                        saturation: 1.02,
                    },
                    BackdropRim {
                        highlight: 0.30,
                        shade: 0.22,
                    },
                )
                .unwrap(),
            ),
            radius: BorderRadius::all(12.0).unwrap(),
            // Row content is inset and already scroll-clipped. Another rounded
            // child mask would consume a third exact clip slot and cut keycaps.
            content_clip: ClipBehavior::None,
            panel_fill: Paint::Solid(Color {
                a: alpha,
                ..foreground
            }),
            ..Self::default()
        })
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
            child: Some(child),
        }
        .build(cx)
    }

    /// Declarative `WithChildren` glass panel for `harbor_widget::view!` trees.
    pub fn glass_panel(self) -> GlassPanel {
        GlassPanel {
            appearance: self,
            child: None,
        }
    }
}

/// Composable glass surface pairing backdrop blur/refraction with box decoration.
#[derive(Clone)]
pub(crate) struct GlassPanel {
    appearance: GlassAppearance,
    child: Option<View>,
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
            card = card.child(child.clone());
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

/// Shared centered modal glass dialog shell (`Portal` + `ModalPointerBarrier` +
/// `FocusScope::modal(true)` + `GlassPanel` + `Padding`).
pub(crate) fn modal_glass_dialog(
    key: impl Into<String>,
    max_width: f32,
    max_height: Option<f32>,
    vertical_padding: f32,
    content: View,
) -> View {
    let mut constraints = ConstrainedBox::new().max_width(max_width);
    if let Some(max_height) = max_height {
        constraints = constraints.max_height(max_height);
    }
    harbor_widget::view! {
        Portal::new().keyed(key.into()) => {
            Stack::new() => {
                View::leaf(ModalPointerBarrier);
                Align::new(Alignment2D::CENTER).insets(Insets::all(12.0)) => {
                    constraints => {
                        FocusScope::new().modal(true) => {
                            GlassAppearance::command_palette().glass_panel() => {
                                Padding::new(Insets {
                                    left: design_system::PANEL_PADDING,
                                    right: design_system::PANEL_PADDING,
                                    top: vertical_padding,
                                    bottom: vertical_padding,
                                }) => {
                                    content;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Product appearance for the main Harbor terminal.
pub struct TerminalDecorationPreset;

impl TerminalDecorationPreset {
    pub fn decoration() -> BoxDecoration {
        let shadow = BoxShadow::new()
            .try_color(Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.10,
            })
            .expect("product shadow color is finite")
            .try_offset(Point::new(0.0, 1.0))
            .expect("product shadow offset is finite")
            .try_blur_radius(1.0)
            .expect("product shadow blur is finite and non-negative");
        BoxDecoration::new()
            .border_radius(
                BorderRadius::all(8.0).expect("product radius is finite and non-negative"),
            )
            .shadow(shadow)
    }

    pub fn container() -> DecoratedBox {
        DecoratedBox::new(Self::decoration()).clip_behavior(ClipBehavior::AntiAlias)
    }
}

/// Transparent modal pointer barrier: leaves the terminal backdrop undimmed while
/// preventing outside clicks/scrolls from activating background panes or rails.
#[derive(Clone)]
pub(crate) struct ModalPointerBarrier;

impl PrimitiveLeaf for ModalPointerBarrier {
    fn intrinsic_size(&self, constraints: BoxConstraints, _metrics: &TextMetrics) -> Size {
        let width = if constraints.max.width.is_finite() {
            constraints.max.width
        } else {
            0.0
        };
        let height = if constraints.max.height.is_finite() {
            constraints.max.height
        } else {
            0.0
        };
        constraints.constrain(Size::new(width, height))
    }

    fn paint_primitives(&self, _rect: Rect, _metrics: &TextMetrics) -> Vec<Primitive> {
        Vec::new()
    }

    fn handle_event(&self, event: &UiEvent, _ctx: &mut EventCtx, _rect: Rect) -> EventHandled {
        match event {
            UiEvent::Pointer(_) | UiEvent::PointerBoundary(_) => EventHandled::Handled,
            _ => EventHandled::Ignored,
        }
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
            let material = row.material.unwrap();
            assert_eq!(row.blur_sigma, 2.0);
            assert_eq!(row.refraction, EdgeRefraction::new(6.0, 2.0).unwrap());
            assert_eq!(material.frost(), [4.0, -0.1]);
            assert_eq!(material.tone(), [0.0, 1.0, 0.0, 1.02]);
            assert_eq!(material.rim(), [0.30, 0.22]);
        }
        assert!(GlassAppearance::command_palette_row(Color::WHITE, Default::default()).is_none());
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
            Primitive::BackdropBlur {
                sigma: 4.0,
                corner_radii: [20.0, 20.0, 20.0, 20.0],
                ..
            }
        )));
        assert!(items.iter().any(|item| matches!(item.primitive,
            Primitive::RoundedQuad { color, corner_radii, .. }
                if Paint::Solid(color) == local.panel_fill && corner_radii == [20.0; 4])));
        assert!(items.iter().any(|item| matches!(item.primitive,
            Primitive::RoundedBorder { color: Color::WHITE, width: 2.0, corner_radii, .. }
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
            Primitive::BackdropBlur {
                sigma: 4.0,
                corner_radii: [20.0, 20.0, 20.0, 20.0],
                ..
            }
        )));
        assert!(items.iter().any(|item| matches!(item.primitive,
            Primitive::RoundedQuad { color, corner_radii, .. }
                if Paint::Solid(color) == local.panel_fill && corner_radii == [20.0; 4])));
        assert!(items.iter().any(|item| matches!(item.primitive,
            Primitive::RoundedBorder { color: Color::WHITE, width: 2.0, corner_radii, .. }
                if corner_radii == [20.0; 4])));
    }
}
