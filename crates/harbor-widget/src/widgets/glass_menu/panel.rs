//! Shared menu panel surface rendering and back/activate callback wiring.

use super::model::{
    GlassMenuEntry, MENU_GAP_DP, MENU_PADDING_DP, MENU_ROW_HEIGHT_DP, MenuNavState, MenuStepOutcome,
};
use crate::GlassStyle;
use crate::construction::IntoChildView;
use crate::decoration::{Border, BorderRadius, BoxDecoration, ClipBehavior};
use crate::icon::LucideIcon;
use crate::input::event::{PointerButton, PointerPhase};
use crate::input::event_ctx::EventHandled;
use crate::layout::{CrossAxisAlignment, Insets, Size};
use crate::paint::Paint;
use crate::scene::primitive::Color;
use crate::signal::Signal;
use crate::view::{BuildCx, Component, View};
use crate::widgets::glass_surface::{surface_or_opaque, tone_foreground, tone_muted_foreground};
use crate::widgets::{
    Column, DecoratedBox, Expanded, Icon, Padding, PointerListener, Row, SizedBox, TextLabel,
};
use std::rc::Rc;

pub(super) type PanelCallbacks = (Rc<dyn Fn()>, Rc<dyn Fn(usize)>);

/// Builds the shared `(on_back, on_activate_index)` callbacks for any menu state signal
/// exposing a [`MenuNavState`].
pub(super) fn make_panel_callbacks<S: Clone + PartialEq + 'static>(
    state: Signal<S>,
    entries: Rc<Vec<GlassMenuEntry>>,
    nav_mut: fn(&mut S) -> &mut MenuNavState,
    on_leaf_activated: impl Fn(&mut S) + 'static,
) -> PanelCallbacks {
    let st_back = state.clone();
    let on_back: Rc<dyn Fn()> = Rc::new(move || {
        let mut next = st_back.read().clone();
        if nav_mut(&mut next).pop_submenu() {
            st_back.set(next);
        }
    });

    let on_leaf = Rc::new(on_leaf_activated);
    let on_activate: Rc<dyn Fn(usize)> = Rc::new(move |idx| {
        let mut next = state.read().clone();
        match nav_mut(&mut next).activate_entry(&entries, idx) {
            Some(MenuStepOutcome::EnteredSubmenu) => state.set(next),
            Some(MenuStepOutcome::ActivatedLeaf(cb)) => {
                on_leaf(&mut next);
                state.set(next);
                if let Some(cb) = cb {
                    cb();
                }
            }
            None => {}
        }
    });

    (on_back, on_activate)
}

/// Renders the shared panel container (`BackdropFilter::glass` or opaque fallback) for menus.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_menu_panel_surface(
    style: GlassStyle,
    glass_enabled: bool,
    size: Size,
    radius: BorderRadius,
    clip_content: bool,
    opaque_fill: Option<Color>,
    opaque_border: Option<Border>,
    content: MenuPanelContent,
) -> View {
    let sized = SizedBox::new(size).expect("valid menu size").child(content);
    let inner: View = if clip_content && glass_enabled && style.enabled {
        DecoratedBox::new(BoxDecoration::new().border_radius(radius))
            .clip_behavior(ClipBehavior::AntiAlias)
            .child(sized)
            .into_child_view()
    } else {
        sized.into_child_view()
    };
    let surface = surface_or_opaque(
        style,
        glass_enabled,
        radius,
        opaque_fill,
        opaque_border,
        inner,
    );
    if clip_content && !(glass_enabled && style.enabled) {
        DecoratedBox::new(BoxDecoration::new().border_radius(radius))
            .clip_behavior(ClipBehavior::AntiAlias)
            .child(surface)
            .into_child_view()
    } else {
        surface
    }
}

/// Descendant label renderer for menu rows so `cx.glass_tone()` adapts contrast automatically.
#[derive(Clone)]
pub(super) struct MenuPanelContent {
    pub(super) entries: Vec<GlassMenuEntry>,
    pub(super) submenu_title: Option<String>,
    pub(super) active_index: Option<usize>,
    pub(super) default_dark: bool,
    pub(super) opacity: f32,
    pub(super) on_back: Rc<dyn Fn()>,
    pub(super) on_activate_index: Rc<dyn Fn(usize)>,
}

impl Component for MenuPanelContent {
    fn build(&self, cx: &mut BuildCx) -> View {
        let opacity = self.opacity.clamp(0.0, 1.0);
        if opacity < 0.05 {
            return SizedBox::new(Size::ZERO).expect("zero size").build(cx);
        }
        let mut fg = tone_foreground(cx, self.default_dark);
        fg.a *= opacity;
        let mut muted = tone_muted_foreground(cx, self.default_dark);
        muted.a *= opacity;
        let mut highlight_bg = if self.default_dark {
            Color::from_srgb_u8(255, 255, 255, 36)
        } else {
            Color::from_srgb_u8(20, 30, 50, 26)
        };
        highlight_bg.a *= opacity;
        let sep_color = Color {
            a: muted.a * 0.28,
            ..muted
        };

        let mut col = Column::new()
            .gap(MENU_GAP_DP)
            .expect("valid menu gap")
            .cross_axis_alignment(CrossAxisAlignment::Stretch);

        if let Some(title) = &self.submenu_title {
            let on_back = self.on_back.clone();
            let back_row = PointerListener::new()
                .on_pointer(move |ev, _ctx, rect| {
                    if ev.phase == PointerPhase::Up
                        && ev.button == PointerButton::Left
                        && rect.contains(ev.position)
                    {
                        on_back();
                        EventHandled::Handled
                    } else {
                        EventHandled::Ignored
                    }
                })
                .child(
                    SizedBox::height(MENU_ROW_HEIGHT_DP)
                        .expect("valid row height")
                        .child(
                            Padding::new(Insets::symmetric(10.0, 4.0))
                                .expect("valid row padding")
                                .child(
                                    Row::new()
                                        .gap(6.0)
                                        .expect("valid back gap")
                                        .cross_axis_alignment(CrossAxisAlignment::Center)
                                        .push_child(
                                            Icon::new(LucideIcon::ArrowLeft)
                                                .size(14.0)
                                                .expect("valid icon size")
                                                .foreground(muted)
                                                .expect("valid muted color"),
                                        )
                                        .push_child(
                                            TextLabel::new(title.clone())
                                                .ellipsis()
                                                .foreground(muted)
                                                .expect("valid muted color"),
                                        ),
                                ),
                        ),
                );
            col = col.push_child(back_row);
        }

        for (idx, entry) in self.entries.iter().enumerate() {
            match entry {
                GlassMenuEntry::Separator => {
                    col = col.push_child(
                        Padding::new(Insets::symmetric(8.0, 4.0))
                            .expect("valid sep padding")
                            .child(
                                SizedBox::height(1.0)
                                    .expect("valid sep height")
                                    .background(sep_color)
                                    .expect("valid sep color"),
                            ),
                    );
                }
                GlassMenuEntry::Item(item) => {
                    let is_active = self.active_index == Some(idx) && !item.disabled;
                    let mut item_fg = fg;
                    if item.disabled {
                        item_fg.a *= 0.42;
                    }
                    let mut row = Row::new()
                        .gap(8.0)
                        .expect("valid item gap")
                        .cross_axis_alignment(CrossAxisAlignment::Center);

                    if let Some(icon) = item.icon {
                        row = row.push_child(
                            Icon::new(icon)
                                .size(14.0)
                                .expect("valid icon size")
                                .foreground(item_fg)
                                .expect("valid item color"),
                        );
                    }
                    row = row.push_child(
                        Expanded::new().child(
                            TextLabel::new(item.label.clone())
                                .ellipsis()
                                .foreground(item_fg)
                                .expect("valid item color"),
                        ),
                    );
                    if let Some(shortcut) = &item.shortcut {
                        row = row.push_child(
                            TextLabel::new(shortcut.clone())
                                .foreground(muted)
                                .expect("valid shortcut color"),
                        );
                    }
                    if item.has_submenu() {
                        row = row.push_child(
                            TextLabel::new(">")
                                .foreground(muted)
                                .expect("valid chevron color"),
                        );
                    }

                    let row_inner = SizedBox::height(MENU_ROW_HEIGHT_DP)
                        .expect("valid row height")
                        .child(
                            Padding::new(Insets::symmetric(10.0, 4.0))
                                .expect("valid row padding")
                                .child(row),
                        );

                    let styled: View = if is_active {
                        DecoratedBox::new(
                            BoxDecoration::new()
                                .try_paint(Paint::Solid(highlight_bg))
                                .expect("valid highlight bg")
                                .border_radius(BorderRadius::all(8.0).expect("valid row radius")),
                        )
                        .child(row_inner)
                        .into_child_view()
                    } else {
                        row_inner.into_child_view()
                    };

                    let on_activate = self.on_activate_index.clone();
                    let disabled = item.disabled;
                    let clickable = PointerListener::new()
                        .on_pointer(move |ev, _ctx, rect| {
                            if !disabled
                                && ev.phase == PointerPhase::Up
                                && ev.button == PointerButton::Left
                                && rect.contains(ev.position)
                            {
                                on_activate(idx);
                                EventHandled::Handled
                            } else {
                                EventHandled::Ignored
                            }
                        })
                        .child(styled);
                    col = col.push_child(clickable);
                }
            }
        }

        Padding::all(MENU_PADDING_DP)
            .expect("valid menu padding")
            .child(col)
            .build(cx)
    }
}
