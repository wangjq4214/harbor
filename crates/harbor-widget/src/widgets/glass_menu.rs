//! Reusable `GlassMenu` (`Morph` liquid opening, press-slide-release selection,
//! in-place submenus, Arrow/Home/End/Escape/type-ahead keyboard navigation) and
//! `GlassContextMenu` (secondary-click viewport-clamped anchored glass menu).
//!
//! Adapted from Glass-HQ/liquid-glass (MIT).
//!
//! Copyright (c) 2026 Glass HQ
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.

use crate::GlassStyle;
use crate::animation::{Morph, MorphConfig, MorphInput};
use crate::construction::{
    ChildConstructionError, Children, IntoChildView, SingleChild, WithChildren,
};
use crate::decoration::{Border, BorderRadius, BoxDecoration, ClipBehavior};
use crate::effects::CursorShape;
use crate::icon::LucideIcon;
use crate::input::event::{Key, KeyboardEvent, PointerButton, PointerPhase, UiEvent};
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{BoxConstraints, CrossAxisAlignment, Insets, Point, Rect, Size};
use crate::paint::Paint;
use crate::scene::primitive::Color;
use crate::signal::Signal;
use crate::text::TextMetrics;
use crate::theme::ColorConfigError;
use crate::view::{AnyView, BuildCx, Component, FocusMetadata, View};
use crate::widgets::glass_surface::{
    LoosePosition, opaque_surface_decoration, tone_foreground, tone_muted_foreground,
};
use crate::widgets::{
    AnchoredOverlay, BackdropFilter, Column, DecoratedBox, Expanded, FocusHandle, GlassGroup, Icon,
    LayoutObserver, Padding, PointerListener, Row, SizedBox, Stack, TextLabel,
};
use std::rc::Rc;
use std::time::{Duration, Instant};

const MENU_ROW_HEIGHT_DP: f32 = 30.0;
const MENU_SEPARATOR_HEIGHT_DP: f32 = 9.0;
const MENU_PADDING_DP: f32 = 6.0;
const MENU_GAP_DP: f32 = 2.0;
const MENU_TRIGGER_GAP_DP: f32 = 6.0;
const TYPE_AHEAD_TIMEOUT: Duration = Duration::from_millis(650);

/// Entry inside a [`GlassMenu`] or [`GlassContextMenu`].
#[derive(Clone)]
pub enum GlassMenuEntry {
    Item(GlassMenuItem),
    Separator,
}

impl From<GlassMenuItem> for GlassMenuEntry {
    fn from(item: GlassMenuItem) -> Self {
        Self::Item(item)
    }
}

/// Interactive item inside a [`GlassMenu`] or [`GlassContextMenu`], supporting
/// optional icon, shortcut hint, disabled state, callback, and in-place submenu.
#[derive(Clone)]
pub struct GlassMenuItem {
    pub(crate) label: String,
    pub(crate) icon: Option<LucideIcon>,
    pub(crate) shortcut: Option<String>,
    pub(crate) disabled: bool,
    pub(crate) submenu: Option<Vec<GlassMenuEntry>>,
    pub(crate) on_select: Option<Rc<dyn Fn()>>,
}

impl GlassMenuItem {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            shortcut: None,
            disabled: false,
            submenu: None,
            on_select: None,
        }
    }

    pub const fn icon(mut self, icon: Option<LucideIcon>) -> Self {
        self.icon = icon;
        self
    }

    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Attaches an in-place submenu opened when this item is activated or `ArrowRight` is pressed.
    pub fn submenu(mut self, entries: impl IntoIterator<Item = GlassMenuEntry>) -> Self {
        self.submenu = Some(entries.into_iter().collect());
        self
    }

    pub fn on_select(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_select = Some(Rc::new(callback));
        self
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn has_submenu(&self) -> bool {
        self.submenu
            .as_ref()
            .is_some_and(|entries| !entries.is_empty())
    }
}

#[derive(Clone, Debug, PartialEq)]
struct MenuRuntimeState {
    open: bool,
    active_index: Option<usize>,
    submenu_path: Vec<usize>,
    press_drag_active: bool,
    dragged_into_menu: bool,
    trigger_size: Size,
    type_ahead: String,
    type_ahead_at: Option<Instant>,
}

impl Default for MenuRuntimeState {
    fn default() -> Self {
        Self {
            open: false,
            active_index: None,
            submenu_path: Vec::new(),
            press_drag_active: false,
            dragged_into_menu: false,
            trigger_size: Size::ZERO,
            type_ahead: String::new(),
            type_ahead_at: None,
        }
    }
}

fn resolve_submenu<'a>(
    root: &'a [GlassMenuEntry],
    path: &[usize],
) -> (&'a [GlassMenuEntry], Option<&'a str>) {
    let mut current = root;
    let mut title = None;
    for &idx in path {
        match current.get(idx) {
            Some(GlassMenuEntry::Item(item)) => {
                if let Some(sub) = &item.submenu {
                    title = Some(item.label.as_str());
                    current = sub.as_slice();
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    (current, title)
}

fn enabled_entry_indices(entries: &[GlassMenuEntry]) -> Vec<usize> {
    entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| match e {
            GlassMenuEntry::Item(item) if !item.disabled => Some(i),
            _ => None,
        })
        .collect()
}

fn menu_panel_height(entries: &[GlassMenuEntry], has_back_header: bool) -> f32 {
    let mut h = 2.0 * MENU_PADDING_DP;
    let mut rows = 0usize;
    if has_back_header {
        h += MENU_ROW_HEIGHT_DP;
        rows += 1;
    }
    for entry in entries {
        h += match entry {
            GlassMenuEntry::Item(_) => MENU_ROW_HEIGHT_DP,
            GlassMenuEntry::Separator => MENU_SEPARATOR_HEIGHT_DP,
        };
        rows += 1;
    }
    if rows > 1 {
        h += (rows - 1) as f32 * MENU_GAP_DP;
    }
    h.max(MENU_ROW_HEIGHT_DP + 2.0 * MENU_PADDING_DP)
}

/// Maps a Y coordinate relative to the top of the menu panel to either `Back` (`Err(())`)
/// or an entry index (`Ok(Some(idx))`).
fn hit_test_menu_row(
    entries: &[GlassMenuEntry],
    has_back_header: bool,
    local_y: f32,
) -> Result<Option<usize>, ()> {
    let mut y = MENU_PADDING_DP;
    if has_back_header {
        if local_y >= y && local_y <= y + MENU_ROW_HEIGHT_DP {
            return Err(());
        }
        y += MENU_ROW_HEIGHT_DP + MENU_GAP_DP;
    }
    for (idx, entry) in entries.iter().enumerate() {
        let row_h = match entry {
            GlassMenuEntry::Item(_) => MENU_ROW_HEIGHT_DP,
            GlassMenuEntry::Separator => MENU_SEPARATOR_HEIGHT_DP,
        };
        if local_y >= y && local_y <= y + row_h {
            return Ok(matches!(entry, GlassMenuEntry::Item(_)).then_some(idx));
        }
        y += row_h + MENU_GAP_DP;
    }
    Ok(None)
}

fn apply_type_ahead(
    state: &mut MenuRuntimeState,
    entries: &[GlassMenuEntry],
    ch: &str,
    now: Instant,
) -> bool {
    let timed_out = state
        .type_ahead_at
        .is_none_or(|prev| now.saturating_duration_since(prev) > TYPE_AHEAD_TIMEOUT);
    if timed_out {
        state.type_ahead.clear();
    }
    state.type_ahead.push_str(&ch.to_lowercase());
    state.type_ahead_at = Some(now);

    let enabled = enabled_entry_indices(entries);
    if enabled.is_empty() {
        return false;
    }
    let find_match = |prefix: &str, start_after: Option<usize>| -> Option<usize> {
        let start_pos = start_after
            .and_then(|cur| enabled.iter().position(|&i| i == cur))
            .map_or(0, |p| (p + 1) % enabled.len());
        for offset in 0..enabled.len() {
            let idx = enabled[(start_pos + offset) % enabled.len()];
            if let Some(GlassMenuEntry::Item(item)) = entries.get(idx)
                && item.label.to_lowercase().starts_with(prefix)
            {
                return Some(idx);
            }
        }
        None
    };

    if let Some(found) = find_match(&state.type_ahead, None) {
        state.active_index = Some(found);
        return true;
    }
    // Fallback: single-character cycling from after current index.
    let single = ch.to_lowercase();
    if let Some(found) = find_match(&single, state.active_index) {
        state.type_ahead = single;
        state.active_index = Some(found);
        return true;
    }
    false
}

/// Liquid Glass dropdown menu with `Morph` two-shape liquid opening from its trigger,
/// single-gesture press-slide-release selection, in-place submenus, full keyboard
/// navigation (`ArrowUp`/`ArrowDown`/`ArrowLeft`/`ArrowRight`/`Home`/`End`/`Enter`/`Space`/`Escape`
/// + type-ahead), `Auto Tone` contrast, and opaque fallback.
#[derive(Clone)]
pub struct GlassMenu {
    trigger_label: String,
    trigger_child: Option<View>,
    entries: Vec<GlassMenuEntry>,
    style: GlassStyle,
    glass_enabled: bool,
    menu_width: f32,
    morph_config: MorphConfig,
    controlled_open: Option<bool>,
    preview_morph_progress: Option<f32>,
    focus_handle: Option<FocusHandle>,
    opaque_fill: Option<Color>,
    opaque_border: Option<Border>,
    on_open_change: Option<Rc<dyn Fn(bool)>>,
    on_dismiss: Option<Rc<dyn Fn()>>,
}

impl Default for GlassMenu {
    fn default() -> Self {
        Self::new("Menu")
    }
}

impl GlassMenu {
    pub fn new(trigger_label: impl Into<String>) -> Self {
        Self {
            trigger_label: trigger_label.into(),
            trigger_child: None,
            entries: Vec::new(),
            style: GlassStyle::regular().dark(true),
            glass_enabled: true,
            menu_width: 220.0,
            morph_config: MorphConfig::default(),
            controlled_open: None,
            preview_morph_progress: None,
            focus_handle: None,
            opaque_fill: None,
            opaque_border: None,
            on_open_change: None,
            on_dismiss: None,
        }
    }

    pub fn item(mut self, item: GlassMenuItem) -> Self {
        self.entries.push(GlassMenuEntry::Item(item));
        self
    }

    pub fn separator(mut self) -> Self {
        self.entries.push(GlassMenuEntry::Separator);
        self
    }

    pub fn entry(mut self, entry: impl Into<GlassMenuEntry>) -> Self {
        self.entries.push(entry.into());
        self
    }

    pub fn entries(mut self, entries: impl IntoIterator<Item = GlassMenuEntry>) -> Self {
        self.entries.extend(entries);
        self
    }

    pub const fn glass_style(mut self, style: GlassStyle) -> Self {
        self.style = style;
        self
    }

    /// Enables or disables glass rendering (`false` emits `0` glass primitives).
    pub const fn glass_enabled(mut self, enabled: bool) -> Self {
        self.glass_enabled = enabled;
        self
    }

    pub fn menu_width(mut self, width: f32) -> Result<Self, crate::LayoutConfigError> {
        crate::layout::configuration::validate_scalar("GlassMenu.menu_width", width)?;
        self.menu_width = width.max(120.0);
        Ok(self)
    }

    pub const fn morph_config(mut self, config: MorphConfig) -> Self {
        self.morph_config = config;
        self
    }

    /// Controls open state externally (uncontrolled by default).
    pub const fn open(mut self, open: bool) -> Self {
        self.controlled_open = Some(open);
        self
    }

    /// Pins `Morph` evaluation to an explicit progress (`0.0..=1.0`) for deterministic previews/tests.
    pub const fn preview_morph_progress(mut self, progress: Option<f32>) -> Self {
        self.preview_morph_progress = progress;
        self
    }

    pub const fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus_handle = Some(handle);
        self
    }

    pub fn opaque_fill(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("GlassMenu.opaque_fill", color)?;
        self.opaque_fill = Some(color);
        Ok(self)
    }

    pub const fn opaque_border(mut self, border: Border) -> Self {
        self.opaque_border = Some(border);
        self
    }

    pub fn on_open_change(mut self, callback: impl Fn(bool) + 'static) -> Self {
        self.on_open_change = Some(Rc::new(callback));
        self
    }

    pub fn on_dismiss(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(callback));
        self
    }

    /// Replaces the default trigger pill with a custom trigger child.
    pub fn trigger(mut self, child: impl IntoChildView) -> Self {
        self.trigger_child = Some(child.into_child_view());
        self
    }
}

impl WithChildren for GlassMenu {
    type Capability = SingleChild;

    fn with_children(mut self, children: Children) -> Result<Self, ChildConstructionError> {
        children.into_single("GlassMenu", &mut self.trigger_child)?;
        Ok(self)
    }
}

/// Descendant label renderer for menu rows so `cx.glass_tone()` adapts contrast automatically.
#[derive(Clone)]
struct MenuPanelContent {
    entries: Vec<GlassMenuEntry>,
    submenu_title: Option<String>,
    active_index: Option<usize>,
    default_dark: bool,
    opacity: f32,
    on_back: Rc<dyn Fn()>,
    on_activate_index: Rc<dyn Fn(usize)>,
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

#[derive(Clone)]
struct TriggerLabelView {
    label: String,
    default_dark: bool,
}

impl Component for TriggerLabelView {
    fn build(&self, cx: &mut BuildCx) -> View {
        let fg = tone_foreground(cx, self.default_dark);
        Padding::new(Insets::symmetric(14.0, 8.0))
            .expect("valid trigger padding")
            .child(
                Row::new()
                    .gap(6.0)
                    .expect("valid trigger gap")
                    .cross_axis_alignment(CrossAxisAlignment::Center)
                    .push_child(
                        TextLabel::new(self.label.clone())
                            .ellipsis()
                            .foreground(fg)
                            .expect("valid trigger label color"),
                    )
                    .push_child(
                        Icon::new(LucideIcon::ChevronDown)
                            .size(14.0)
                            .expect("valid chevron size")
                            .foreground(fg)
                            .expect("valid chevron color"),
                    ),
            )
            .build(cx)
    }
}

impl Component for GlassMenu {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx.use_state(MenuRuntimeState::default);
        cx.track(&state);
        let cur = state.read().clone();
        let is_open = self.controlled_open.unwrap_or(cur.open);

        let (active_entries, submenu_title) = resolve_submenu(&self.entries, &cur.submenu_path);
        let has_back = !cur.submenu_path.is_empty();

        let trigger_size = if cur.trigger_size.width > 1.0 && cur.trigger_size.height > 1.0 {
            cur.trigger_size
        } else {
            Size::new(136.0, 36.0)
        };
        let trigger_rect = Rect::from_min_size(Point::ZERO, trigger_size);
        let menu_h = menu_panel_height(active_entries, has_back);
        let menu_rect = Rect::from_min_size(
            Point::new(0.0, trigger_size.height + MENU_TRIGGER_GAP_DP),
            Size::new(self.menu_width, menu_h),
        );

        let morph_input = MorphInput {
            open: is_open,
            trigger_rect,
            menu_rect,
        };
        let morph_out = if let Some(forced_p) = self.preview_morph_progress {
            Morph::evaluate_geometry(self.morph_config, morph_input, forced_p, false)
        } else {
            Morph::use_motion(cx, self.morph_config, morph_input)
        };

        let trigger_radius =
            BorderRadius::all(self.morph_config.trigger_radii[0]).unwrap_or_default();
        let trigger_inner: View = self.trigger_child.clone().unwrap_or_else(|| {
            TriggerLabelView {
                label: self.trigger_label.clone(),
                default_dark: self.style.is_dark(),
            }
            .into_child_view()
        });
        let st_layout = state.clone();
        let trigger_observed = LayoutObserver::new(move |rect| {
            let mut next = st_layout.read().clone();
            if next.trigger_size != rect.size() {
                next.trigger_size = rect.size();
                st_layout.set(next);
            }
        })
        .child(trigger_inner);

        let dark = self.style.is_dark();
        let glass_enabled = self.glass_enabled && self.style.enabled;
        let trigger_surface: View = if glass_enabled {
            BackdropFilter::glass(self.style)
                .border_radius(trigger_radius)
                .child(trigger_observed)
                .into_child_view()
        } else {
            let deco = opaque_surface_decoration(
                dark,
                trigger_radius,
                self.opaque_fill.or(self.style.fallback_fill),
                self.opaque_border.or(self.style.fallback_border),
            );
            DecoratedBox::new(deco)
                .child(trigger_observed)
                .into_child_view()
        };

        let entries_rc = Rc::new(self.entries.clone());
        let st_back = state.clone();
        let on_back: Rc<dyn Fn()> = Rc::new(move || {
            let mut next = st_back.read().clone();
            next.submenu_path.pop();
            next.active_index = None;
            st_back.set(next);
        });

        let st_act = state.clone();
        let entries_act = Rc::clone(&entries_rc);
        let on_open_change_act = self.on_open_change.clone();
        let on_activate_index: Rc<dyn Fn(usize)> = Rc::new(move |idx| {
            let mut next = st_act.read().clone();
            let (cur_entries, _) = resolve_submenu(&entries_act, &next.submenu_path);
            let Some(GlassMenuEntry::Item(item)) = cur_entries.get(idx) else {
                return;
            };
            if item.disabled {
                return;
            }
            if item.has_submenu() {
                next.submenu_path.push(idx);
                let (sub_entries, _) = resolve_submenu(&entries_act, &next.submenu_path);
                next.active_index = enabled_entry_indices(sub_entries).first().copied();
                st_act.set(next);
            } else {
                let cb = item.on_select.clone();
                next.open = false;
                next.submenu_path.clear();
                next.active_index = None;
                next.press_drag_active = false;
                next.dragged_into_menu = false;
                st_act.set(next);
                if let Some(on_open) = &on_open_change_act {
                    on_open(false);
                }
                if let Some(cb) = cb {
                    cb();
                }
            }
        });

        let menu_layer: View = if morph_out.mounted {
            let m_rect = morph_out.menu_shape.rect;
            let m_size = m_rect.size();
            let m_radius =
                BorderRadius::all(morph_out.menu_shape.corner_radii[0]).unwrap_or_default();
            let content = MenuPanelContent {
                entries: active_entries.to_vec(),
                submenu_title: submenu_title.map(str::to_string),
                active_index: cur.active_index,
                default_dark: dark,
                opacity: morph_out.content_opacity,
                on_back: Rc::clone(&on_back),
                on_activate_index: Rc::clone(&on_activate_index),
            };
            let menu_surface: View = if glass_enabled {
                let clipped_content =
                    DecoratedBox::new(BoxDecoration::new().border_radius(m_radius))
                        .clip_behavior(ClipBehavior::AntiAlias)
                        .child(
                            SizedBox::new(m_size)
                                .expect("valid morph size")
                                .child(content),
                        );
                BackdropFilter::glass(self.style)
                    .border_radius(m_radius)
                    .child(clipped_content)
                    .into_child_view()
            } else {
                let deco = opaque_surface_decoration(
                    dark,
                    m_radius,
                    self.opaque_fill.or(self.style.fallback_fill),
                    self.opaque_border.or(self.style.fallback_border),
                );
                DecoratedBox::new(deco)
                    .clip_behavior(ClipBehavior::AntiAlias)
                    .child(
                        SizedBox::new(m_size)
                            .expect("valid morph size")
                            .child(content),
                    )
                    .into_child_view()
            };
            LoosePosition::new(m_rect.min)
                .child(menu_surface)
                .into_child_view()
        } else {
            SizedBox::new(Size::ZERO)
                .expect("zero size")
                .into_child_view()
        };

        let morph_stack = Stack::new()
            .push_child(menu_layer)
            .push_child(LoosePosition::new(Point::ZERO).child(trigger_surface));

        let grouped: View = if glass_enabled {
            GlassGroup::new(self.style)
                .melt(morph_out.melt)
                .expect("valid morph melt")
                .soft(morph_out.soft)
                .expect("valid morph soft")
                .child(morph_stack)
                .into_child_view()
        } else {
            morph_stack.into_child_view()
        };

        View::new(
            GlassMenuSurface {
                state,
                entries: entries_rc,
                controlled_open: self.controlled_open,
                trigger_rect,
                menu_rect,
                focus_handle: self.focus_handle,
                on_open_change: self.on_open_change.clone(),
                on_dismiss: self.on_dismiss.clone(),
            },
            vec![grouped],
            None,
        )
    }
}

struct GlassMenuSurface {
    state: Signal<MenuRuntimeState>,
    entries: Rc<Vec<GlassMenuEntry>>,
    controlled_open: Option<bool>,
    trigger_rect: Rect,
    menu_rect: Rect,
    focus_handle: Option<FocusHandle>,
    on_open_change: Option<Rc<dyn Fn(bool)>>,
    on_dismiss: Option<Rc<dyn Fn()>>,
}

impl GlassMenuSurface {
    fn is_open(&self) -> bool {
        self.controlled_open
            .unwrap_or_else(|| self.state.read().open)
    }

    fn set_open(&self, next: &mut MenuRuntimeState, open: bool, dismissed: bool) {
        next.open = open;
        if !open {
            next.submenu_path.clear();
            next.active_index = None;
            next.press_drag_active = false;
            next.dragged_into_menu = false;
            next.type_ahead.clear();
        }
        if let Some(cb) = &self.on_open_change {
            cb(open);
        }
        if dismissed && let Some(cb) = &self.on_dismiss {
            cb();
        }
    }

    fn activate_entry(&self, next: &mut MenuRuntimeState, idx: usize) -> Option<Rc<dyn Fn()>> {
        let (cur_entries, _) = resolve_submenu(&self.entries, &next.submenu_path);
        let GlassMenuEntry::Item(item) = cur_entries.get(idx)? else {
            return None;
        };
        if item.disabled {
            return None;
        }
        if item.has_submenu() {
            next.submenu_path.push(idx);
            let (sub_entries, _) = resolve_submenu(&self.entries, &next.submenu_path);
            next.active_index = enabled_entry_indices(sub_entries).first().copied();
            next.type_ahead.clear();
            None
        } else {
            let cb = item.on_select.clone();
            self.set_open(next, false, false);
            cb
        }
    }
}

impl AnyView for GlassMenuSurface {
    fn layout_children(
        &self,
        constraints: BoxConstraints,
        children: &[Size],
        _: &TextMetrics,
    ) -> (Size, Vec<Point>) {
        (
            constraints.constrain(children.first().copied().unwrap_or(Size::ZERO)),
            vec![Point::ZERO; children.len()],
        )
    }

    fn focus_metadata(&self) -> Option<FocusMetadata> {
        Some(FocusMetadata {
            enabled: true,
            participates_in_tab_traversal: true,
            order: 0,
            handle: self.focus_handle.map(|h| h.0),
        })
    }

    fn pointer_cursor(&self) -> Option<CursorShape> {
        Some(CursorShape::Pointer)
    }

    fn handle_event(&self, event: &UiEvent, ctx: &mut EventCtx, rect: Rect) -> EventHandled {
        match event {
            UiEvent::Pointer(pointer) => {
                let local = Point::new(
                    pointer.position.x - rect.min.x,
                    pointer.position.y - rect.min.y,
                );
                let in_trigger = self.trigger_rect.contains(local);
                let in_menu = self.menu_rect.contains(local);
                let mut next = self.state.read().clone();
                let open = self.is_open();

                match pointer.phase {
                    PointerPhase::Down if pointer.button == PointerButton::Left => {
                        if in_trigger {
                            ctx.request_focus_from_pointer();
                            if !open {
                                self.set_open(&mut next, true, false);
                                next.press_drag_active = true;
                                next.dragged_into_menu = false;
                                ctx.capture_pointer(pointer.pointer_id);
                                self.state.set(next);
                                return EventHandled::Handled;
                            } else {
                                self.set_open(&mut next, false, true);
                                self.state.set(next);
                                return EventHandled::Handled;
                            }
                        }
                        if open && in_menu {
                            ctx.request_focus_from_pointer();
                            return EventHandled::Ignored;
                        }
                        EventHandled::Ignored
                    }
                    PointerPhase::Move if open && (next.press_drag_active || in_menu) => {
                        if in_menu {
                            let (cur_entries, _) =
                                resolve_submenu(&self.entries, &next.submenu_path);
                            let has_back = !next.submenu_path.is_empty();
                            let rel_y = local.y - self.menu_rect.min.y;
                            if let Ok(Some(idx)) = hit_test_menu_row(cur_entries, has_back, rel_y) {
                                if next.press_drag_active {
                                    next.dragged_into_menu = true;
                                }
                                if matches!(
                                    cur_entries.get(idx),
                                    Some(GlassMenuEntry::Item(item)) if !item.disabled
                                ) {
                                    next.active_index = Some(idx);
                                }
                            }
                            self.state.set(next);
                            if self.state.read().press_drag_active {
                                return EventHandled::Handled;
                            }
                        }
                        EventHandled::Ignored
                    }
                    PointerPhase::Up if next.press_drag_active => {
                        ctx.release_pointer(pointer.pointer_id);
                        next.press_drag_active = false;
                        let mut callback = None;
                        if in_menu && next.dragged_into_menu {
                            let (cur_entries, _) =
                                resolve_submenu(&self.entries, &next.submenu_path);
                            let has_back = !next.submenu_path.is_empty();
                            let rel_y = local.y - self.menu_rect.min.y;
                            match hit_test_menu_row(cur_entries, has_back, rel_y) {
                                Err(()) => {
                                    next.submenu_path.pop();
                                    next.active_index = None;
                                }
                                Ok(Some(idx)) => {
                                    callback = self.activate_entry(&mut next, idx);
                                }
                                Ok(None) => {}
                            }
                        }
                        next.dragged_into_menu = false;
                        self.state.set(next);
                        if let Some(cb) = callback {
                            cb();
                        }
                        EventHandled::Handled
                    }
                    PointerPhase::Cancel if next.press_drag_active => {
                        ctx.release_pointer(pointer.pointer_id);
                        next.press_drag_active = false;
                        next.dragged_into_menu = false;
                        self.state.set(next);
                        EventHandled::Ignored
                    }
                    _ => EventHandled::Ignored,
                }
            }
            UiEvent::Keyboard(KeyboardEvent::KeyDown { key, modifiers, .. }) => {
                let mut next = self.state.read().clone();
                let open = self.is_open();

                if !open {
                    let should_open = matches!(
                        key,
                        Key::Enter | Key::NumpadEnter | Key::Space | Key::ArrowDown
                    );
                    if should_open {
                        self.set_open(&mut next, true, false);
                        next.active_index = enabled_entry_indices(&self.entries).first().copied();
                        self.state.set(next);
                        return EventHandled::Handled;
                    }
                    return EventHandled::Ignored;
                }

                let (cur_entries, _) = resolve_submenu(&self.entries, &next.submenu_path);
                let enabled = enabled_entry_indices(cur_entries);
                let mut callback = None;

                let handled = match key {
                    Key::Escape => {
                        self.set_open(&mut next, false, true);
                        true
                    }
                    Key::ArrowDown => {
                        if !enabled.is_empty() {
                            next.active_index = Some(match next.active_index {
                                Some(cur) => enabled
                                    .iter()
                                    .copied()
                                    .find(|&i| i > cur)
                                    .unwrap_or(enabled[0]),
                                None => enabled[0],
                            });
                        }
                        true
                    }
                    Key::ArrowUp => {
                        if !enabled.is_empty() {
                            next.active_index = Some(match next.active_index {
                                Some(cur) => enabled
                                    .iter()
                                    .rev()
                                    .copied()
                                    .find(|&i| i < cur)
                                    .unwrap_or(*enabled.last().unwrap()),
                                None => *enabled.last().unwrap(),
                            });
                        }
                        true
                    }
                    Key::Home => {
                        next.active_index = enabled.first().copied();
                        true
                    }
                    Key::End => {
                        next.active_index = enabled.last().copied();
                        true
                    }
                    Key::ArrowRight => {
                        if let Some(idx) = next.active_index
                            && let Some(GlassMenuEntry::Item(item)) = cur_entries.get(idx)
                            && !item.disabled
                            && item.has_submenu()
                        {
                            callback = self.activate_entry(&mut next, idx);
                            true
                        } else {
                            false
                        }
                    }
                    Key::ArrowLeft => {
                        if !next.submenu_path.is_empty() {
                            next.submenu_path.pop();
                            next.active_index = None;
                            next.type_ahead.clear();
                            true
                        } else {
                            false
                        }
                    }
                    Key::Enter | Key::NumpadEnter | Key::Space => {
                        if let Some(idx) = next.active_index {
                            callback = self.activate_entry(&mut next, idx);
                            true
                        } else {
                            false
                        }
                    }
                    Key::Character(ch) if !modifiers.ctrl && !modifiers.alt && !modifiers.meta => {
                        let mut buf = [0u8; 4];
                        let s = ch.encode_utf8(&mut buf);
                        apply_type_ahead(&mut next, cur_entries, s, Instant::now())
                    }
                    _ => false,
                };

                if handled {
                    self.state.set(next);
                    if let Some(cb) = callback {
                        cb();
                    }
                    EventHandled::Handled
                } else {
                    EventHandled::Ignored
                }
            }
            _ => EventHandled::Ignored,
        }
    }
}

// ── GlassContextMenu ────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default, PartialEq)]
struct ContextMenuState {
    anchor: Option<Point>,
    active_index: Option<usize>,
    submenu_path: Vec<usize>,
}

/// Secondary-click Liquid Glass context menu mounted via [`AnchoredOverlay`] so
/// it automatically flips and clamps inside viewport bounds.
#[derive(Clone)]
pub struct GlassContextMenu {
    entries: Vec<GlassMenuEntry>,
    style: GlassStyle,
    glass_enabled: bool,
    menu_width: f32,
    border_radius: BorderRadius,
    opaque_fill: Option<Color>,
    opaque_border: Option<Border>,
    on_dismiss: Option<Rc<dyn Fn()>>,
    child: Option<View>,
}

impl Default for GlassContextMenu {
    fn default() -> Self {
        Self::new()
    }
}

impl GlassContextMenu {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            style: GlassStyle::regular().dark(true),
            glass_enabled: true,
            menu_width: 220.0,
            border_radius: BorderRadius::all(16.0).expect("valid context menu radius"),
            opaque_fill: None,
            opaque_border: None,
            on_dismiss: None,
            child: None,
        }
    }

    pub fn item(mut self, item: GlassMenuItem) -> Self {
        self.entries.push(GlassMenuEntry::Item(item));
        self
    }

    pub fn separator(mut self) -> Self {
        self.entries.push(GlassMenuEntry::Separator);
        self
    }

    pub fn entry(mut self, entry: impl Into<GlassMenuEntry>) -> Self {
        self.entries.push(entry.into());
        self
    }

    pub fn entries(mut self, entries: impl IntoIterator<Item = GlassMenuEntry>) -> Self {
        self.entries.extend(entries);
        self
    }

    pub const fn glass_style(mut self, style: GlassStyle) -> Self {
        self.style = style;
        self
    }

    /// Enables or disables glass rendering (`false` emits `0` glass primitives).
    pub const fn glass_enabled(mut self, enabled: bool) -> Self {
        self.glass_enabled = enabled;
        self
    }

    pub fn menu_width(mut self, width: f32) -> Result<Self, crate::LayoutConfigError> {
        crate::layout::configuration::validate_scalar("GlassContextMenu.menu_width", width)?;
        self.menu_width = width.max(120.0);
        Ok(self)
    }

    pub const fn border_radius(mut self, radius: BorderRadius) -> Self {
        self.border_radius = radius;
        self
    }

    pub fn opaque_fill(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("GlassContextMenu.opaque_fill", color)?;
        self.opaque_fill = Some(color);
        Ok(self)
    }

    pub const fn opaque_border(mut self, border: Border) -> Self {
        self.opaque_border = Some(border);
        self
    }

    pub fn on_dismiss(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(callback));
        self
    }

    pub fn child(mut self, child: impl IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }
}

impl WithChildren for GlassContextMenu {
    type Capability = SingleChild;

    fn with_children(mut self, children: Children) -> Result<Self, ChildConstructionError> {
        children.into_single("GlassContextMenu", &mut self.child)?;
        Ok(self)
    }
}

impl Component for GlassContextMenu {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx.use_state(ContextMenuState::default);
        cx.track(&state);
        let cur = state.read().clone();

        let st_open = state.clone();
        let target_listener = PointerListener::new()
            .on_pointer(move |pointer, _ctx, rect| {
                if pointer.phase == PointerPhase::Down
                    && pointer.button == PointerButton::Right
                    && rect.contains(pointer.position)
                {
                    let mut next = st_open.read().clone();
                    next.anchor = Some(pointer.position);
                    next.submenu_path.clear();
                    next.active_index = None;
                    st_open.set(next);
                    EventHandled::Handled
                } else {
                    EventHandled::Ignored
                }
            })
            .child(self.child.clone().unwrap_or_else(|| {
                SizedBox::new(Size::ZERO)
                    .expect("zero size")
                    .into_child_view()
            }));

        let Some(anchor) = cur.anchor else {
            return Stack::new()
                .push_child(target_listener)
                .push_child(SizedBox::new(Size::ZERO).expect("zero size"))
                .build(cx);
        };

        let entries_rc = Rc::new(self.entries.clone());
        let (active_entries, submenu_title) = resolve_submenu(&self.entries, &cur.submenu_path);
        let has_back = !cur.submenu_path.is_empty();
        let menu_h = menu_panel_height(active_entries, has_back);

        let st_dismiss = state.clone();
        let on_dismiss_cb = self.on_dismiss.clone();
        let dismiss_fn = Rc::new(move || {
            let mut next = st_dismiss.read().clone();
            next.anchor = None;
            next.submenu_path.clear();
            next.active_index = None;
            st_dismiss.set(next);
            if let Some(cb) = &on_dismiss_cb {
                cb();
            }
        });

        let st_back = state.clone();
        let on_back: Rc<dyn Fn()> = Rc::new(move || {
            let mut next = st_back.read().clone();
            next.submenu_path.pop();
            next.active_index = None;
            st_back.set(next);
        });

        let st_act = state.clone();
        let entries_act = Rc::clone(&entries_rc);
        let on_activate: Rc<dyn Fn(usize)> = Rc::new(move |idx| {
            let mut next = st_act.read().clone();
            let (cur_entries, _) = resolve_submenu(&entries_act, &next.submenu_path);
            let Some(GlassMenuEntry::Item(item)) = cur_entries.get(idx) else {
                return;
            };
            if item.disabled {
                return;
            }
            if item.has_submenu() {
                next.submenu_path.push(idx);
                let (sub_entries, _) = resolve_submenu(&entries_act, &next.submenu_path);
                next.active_index = enabled_entry_indices(sub_entries).first().copied();
                st_act.set(next);
            } else {
                let cb = item.on_select.clone();
                next.anchor = None;
                next.submenu_path.clear();
                next.active_index = None;
                st_act.set(next);
                if let Some(cb) = cb {
                    cb();
                }
            }
        });

        let content = MenuPanelContent {
            entries: active_entries.to_vec(),
            submenu_title: submenu_title.map(str::to_string),
            active_index: cur.active_index,
            default_dark: self.style.is_dark(),
            opacity: 1.0,
            on_back,
            on_activate_index: on_activate,
        };

        let sized_content = SizedBox::new(Size::new(self.menu_width, menu_h))
            .expect("valid context menu size")
            .child(content);

        let panel: View = if self.glass_enabled && self.style.enabled {
            BackdropFilter::glass(self.style)
                .border_radius(self.border_radius)
                .child(sized_content)
                .into_child_view()
        } else {
            let deco = opaque_surface_decoration(
                self.style.is_dark(),
                self.border_radius,
                self.opaque_fill.or(self.style.fallback_fill),
                self.opaque_border.or(self.style.fallback_border),
            );
            DecoratedBox::new(deco)
                .child(sized_content)
                .into_child_view()
        };

        let dismiss_for_overlay = Rc::clone(&dismiss_fn);
        let overlay = AnchoredOverlay::point(anchor)
            .dismiss_on_escape(true)
            .on_dismiss(move || dismiss_for_overlay())
            .child(panel);

        Stack::new()
            .push_child(target_listener)
            .push_child(overlay)
            .build(cx)
    }
}
