//! Harbor's floating configuration-notice presentation.

use crate::appearance::{
    GlassAppearance, SurfaceTier,
    design_system::{self, ProductTokens},
    glass_icon_button_style,
};
use harbor_app::workspace::ResolvedAppearance;
use harbor_widget::prelude::*;
use harbor_widget::widgets::notification_card::NotificationCardStyle;

/// Harbor's root escape, top-right placement and product presentation preset.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn configuration_notification(
    title: &'static str,
    message: String,
    top_offset: f32,
    on_dismiss: impl Fn() + 'static,
) -> impl Component {
    configuration_notification_with_appearance(
        title,
        message,
        top_offset,
        ResolvedAppearance::default(),
        on_dismiss,
    )
}

pub(crate) fn configuration_notification_with_appearance(
    title: impl Into<String>,
    message: String,
    top_offset: f32,
    resolved_appearance: ResolvedAppearance,
    on_dismiss: impl Fn() + 'static,
) -> impl Component {
    let notification = NotificationCard::new(message, on_dismiss)
        .title(title.into())
        .max_lines(4)
        .close_alignment(PositionAlignment::Start);
    move |cx: &mut BuildCx| {
        let tokens = ProductTokens::resolve(resolved_appearance);
        let appearance = GlassAppearance::for_tier(SurfaceTier::ToastNotice, resolved_appearance);
        let card = notification
            .clone()
            .detail_foreground(tokens.secondary)
            .expect("valid detail foreground")
            .style(NotificationCardStyle {
                foreground: Some(tokens.foreground),
                // The shared material owns the fill; an opaque card would hide its filter.
                background: Some(Color::TRANSPARENT),
                ..Default::default()
            })
            .expect("valid notification style")
            .close_button_style(glass_icon_button_style(cx, resolved_appearance))
            .expect("valid close style");
        harbor_widget::view! {
            Portal::new()
                => Align::new(Alignment2D::TOP_RIGHT)
                    .insets(Insets::trbl(
                        top_offset + design_system::SPACE_3,
                        design_system::SPACE_3,
                        design_system::SPACE_3,
                        design_system::SPACE_3,
                    ))
                => appearance.glass_panel()
                => card;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn long_notification_has_one_title_four_detail_lines_and_top_right_close() {
        use harbor_widget::{
            ext::{Primitive, Viewport},
            runtime::Runtime,
        };
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(640, 300, 1.0));
        runtime.set_root(configuration_notification(
            "Configuration reload",
            "Details ".repeat(1000),
            0.0,
            || {},
        ));
        runtime.update(Instant::now());
        let items = &runtime.pending_delta().unwrap().added;
        let text: Vec<_> = items
            .iter()
            .filter_map(|item| match &item.primitive {
                Primitive::Text {
                    text,
                    origin,
                    color,
                    ..
                } => Some((text.as_ref(), *origin, *color)),
                _ => None,
            })
            .collect();
        assert_eq!(text.len(), 5);
        assert_eq!(text[0].0, "Configuration reload");
        assert!(text[0].2.a > text[1].2.a);
        assert!(text[4].0.ends_with('…'));
        let close = items
            .iter()
            .find_map(|item| match item.primitive {
                Primitive::Icon {
                    icon: LucideIcon::X,
                    rect,
                    ..
                } => Some(rect),
                _ => None,
            })
            .unwrap();
        assert!(
            close.max.y < text[1].1.y,
            "close remains beside heading, not midway down detail"
        );
    }

    #[test]
    fn notification_glass_and_top_right_close_share_search_feedback_at_multiple_scales() {
        use harbor_widget::{
            ext::{PointerButton, PointerEvent, PointerPhase, Primitive, UiEvent, Viewport},
            runtime::Runtime,
        };
        use std::{cell::Cell, rc::Rc};

        fn close_icon(runtime: &Runtime) -> (Rect, Color) {
            let delta = runtime.pending_delta().unwrap();
            delta
                .added
                .iter()
                .chain(&delta.modified)
                .find_map(|item| match item.primitive {
                    Primitive::Icon {
                        icon: LucideIcon::X,
                        rect,
                        color,
                    } => Some((rect, color)),
                    _ => None,
                })
                .expect("vector close icon")
        }
        fn pointer(runtime: &mut Runtime, position: Point, phase: PointerPhase) {
            runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
                position,
                phase,
                PointerButton::Left,
                1,
            )));
            runtime.update(Instant::now());
        }
        for (width, height, scale) in [(800, 400, 1.0), (800, 400, 1.5), (320, 200, 1.0)] {
            let dismissed = Rc::new(Cell::new(0));
            let count = dismissed.clone();
            let mut runtime = Runtime::new();
            runtime.set_viewport(Viewport::new(width, height, scale));
            runtime.set_root(configuration_notification(
                "Configuration reload",
                "Invalid settings; previously accepted configuration remains effective".into(),
                0.0,
                move || {
                    count.set(count.get() + 1);
                },
            ));
            runtime.update(Instant::now());
            let items = &runtime.pending_delta().unwrap().added;
            let appearance = GlassAppearance::for_appearance(ResolvedAppearance::default(), false);
            let (index, panel) = items
                .iter()
                .enumerate()
                .find_map(|(i, item)| match item.primitive {
                    Primitive::Glass {
                        rect,
                        corner_radii,
                        spec,
                        ..
                    } if Some(spec.style()) == appearance.glass_style
                        && corner_radii == [design_system::PANEL_RADIUS; 4] =>
                    {
                        Some((i, rect))
                    }
                    _ => None,
                })
                .expect("real shared liquid glass filter, not opacity-only imitation");
            assert!(
                items
                    .iter()
                    .skip(index + 1)
                    .any(|item| matches!(item.primitive, Primitive::Text { .. })),
                "foreground is painted after filtering"
            );
            assert!(items.iter().any(|item| matches!(item.primitive, Primitive::Quad { paint, .. } if paint == appearance.panel_fill)));
            assert!(
                !items.iter().any(
                    |item| matches!(item.primitive, Primitive::Quad { paint: Paint::Solid(color), .. } if color.a > 0.0)
                ),
                "no opaque inner card or independent close tile"
            );
            assert!(panel.size().width <= 520.0);
            assert!((panel.max.x - (width as f32 / scale - 12.0)).abs() < 0.01);
            let (close, normal) = close_icon(&runtime);
            assert_eq!(close.size().width, 18.0);
            assert_eq!(close.size().height, 18.0);
            assert!((close.min.y - (panel.min.y + 7.0)).abs() < 0.01);
            assert_eq!(normal.a, 0.78);
            let center = Point::new(
                (close.min.x + close.max.x) / 2.0,
                (close.min.y + close.max.y) / 2.0,
            );
            pointer(&mut runtime, center, PointerPhase::Move);
            assert_eq!(close_icon(&runtime).1.a, 1.0);
            pointer(&mut runtime, Point::ZERO, PointerPhase::Move);
            assert_eq!(
                close_icon(&runtime).1,
                normal,
                "leaving restores rest appearance"
            );
            pointer(&mut runtime, center, PointerPhase::Down);
            assert_eq!(close_icon(&runtime).1.a, 0.5);
            pointer(&mut runtime, center, PointerPhase::Cancel);
            assert_eq!(close_icon(&runtime).1, normal);
            assert_eq!(dismissed.get(), 0);
            pointer(&mut runtime, center, PointerPhase::Down);
            pointer(
                &mut runtime,
                Point::new(panel.min.x + 8.0, center.y),
                PointerPhase::Move,
            );
            pointer(
                &mut runtime,
                Point::new(panel.min.x + 8.0, center.y),
                PointerPhase::Up,
            );
            assert_eq!(dismissed.get(), 0, "release outside close must cancel");
            pointer(&mut runtime, center, PointerPhase::Down);
            pointer(&mut runtime, center, PointerPhase::Up);
            assert_eq!(dismissed.get(), 1);
            assert!(
                runtime.input().focused().is_none(),
                "close never steals focus"
            );
        }
    }

    #[test]
    fn close_button_tracks_resolved_appearance_over_mismatched_ambient_theme() {
        use harbor_app::workspace::ResolvedAppearancePreset;
        use harbor_widget::{
            ext::{Primitive, Viewport},
            runtime::Runtime,
        };

        for (ambient_preset, card_preset, expect_dark_ink) in [
            (
                ResolvedAppearancePreset::Dark,
                ResolvedAppearancePreset::Light,
                true,
            ),
            (
                ResolvedAppearancePreset::Light,
                ResolvedAppearancePreset::Dark,
                false,
            ),
            (
                ResolvedAppearancePreset::Light,
                ResolvedAppearancePreset::HighContrast,
                false,
            ),
        ] {
            let ambient = design_system::theme_for(
                &Theme::default(),
                ResolvedAppearance {
                    preset: ambient_preset,
                    ..ResolvedAppearance::default()
                },
            );
            let card_appearance = ResolvedAppearance {
                preset: card_preset,
                ..ResolvedAppearance::default()
            };
            let mut runtime = Runtime::new();
            runtime.set_viewport(Viewport::new(800, 400, 1.0));
            runtime.set_root(
                ThemeProvider::new(ambient)
                    .expect("valid ambient theme")
                    .child(configuration_notification_with_appearance(
                        "Notice",
                        "Color check".into(),
                        0.0,
                        card_appearance,
                        || {},
                    )),
            );
            runtime.update(Instant::now());
            let delta = runtime.pending_delta().unwrap();
            let close_color = delta
                .added
                .iter()
                .find_map(|item| match item.primitive {
                    Primitive::Icon {
                        icon: LucideIcon::X,
                        color,
                        ..
                    } => Some(color),
                    _ => None,
                })
                .expect("notification close icon");
            let expected_fg = ProductTokens::resolve(card_appearance).foreground;
            assert!(
                (close_color.r - expected_fg.r).abs() < 1e-4
                    && (close_color.g - expected_fg.g).abs() < 1e-4
                    && (close_color.b - expected_fg.b).abs() < 1e-4,
                "close icon color {close_color:?} should match card preset {card_preset:?} foreground {expected_fg:?} despite ambient {ambient_preset:?}"
            );
            assert_eq!(close_color.r < 0.2, expect_dark_ink);
        }
    }
}
