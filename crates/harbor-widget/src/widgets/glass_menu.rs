//! Reusable `GlassMenu` (`Morph` liquid opening, press-slide-release selection,
//! in-place submenus, Arrow/Home/End/Escape/type-ahead keyboard navigation) and
//! `GlassContextMenu` (secondary-click viewport-clamped anchored glass menu).
//!
//! Adapted from Glass-HQ/liquid-glass (MIT).
//! Copyright (c) 2026 Glass HQ.

mod context_menu;
mod model;
mod panel;

pub use context_menu::GlassContextMenu;
pub use model::{GlassMenuEntry, GlassMenuItem};

use model::{
    MenuConfig, MenuKeyOutcome, MenuNavState, MenuStepOutcome, enabled_entry_indices,
    handle_menu_key, hit_test_menu_row, menu_panel_height, resolve_submenu,
};
use panel::{MenuPanelContent, build_menu_panel_surface, make_panel_callbacks};

use crate::GlassStyle;
use crate::animation::{Morph, MorphConfig, MorphInput};
use crate::construction::{
    ChildConstructionError, Children, IntoChildView, SingleChild, WithChildren,
};
use crate::decoration::{Border, BorderRadius};
use crate::effects::CursorShape;
use crate::icon::LucideIcon;
use crate::input::event::{Key, KeyboardEvent, PointerButton, PointerPhase, UiEvent};
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{BoxConstraints, CrossAxisAlignment, Insets, Point, Rect, Size};
use crate::scene::primitive::Color;
use crate::signal::Signal;
use crate::text::TextMetrics;
use crate::theme::ColorConfigError;
use crate::view::{AnyView, BuildCx, Component, FocusMetadata, View};
use crate::widgets::glass_surface::{LoosePosition, surface_or_opaque, tone_foreground};
use crate::widgets::{
    FocusHandle, GlassGroup, Icon, LayoutObserver, Padding, Row, SizedBox, Stack, TextLabel,
};
use std::rc::Rc;
use std::time::Instant;

const MENU_TRIGGER_GAP_DP: f32 = 6.0;

#[derive(Clone, Debug, PartialEq)]
struct MenuRuntimeState {
    open: bool,
    nav: MenuNavState,
    press_drag_active: bool,
    dragged_into_menu: bool,
    trigger_size: Size,
}

impl Default for MenuRuntimeState {
    fn default() -> Self {
        Self {
            open: false,
            nav: MenuNavState::default(),
            press_drag_active: false,
            dragged_into_menu: false,
            trigger_size: Size::ZERO,
        }
    }
}

impl MenuRuntimeState {
    fn reset_closed(&mut self) {
        self.open = false;
        self.nav.clear();
        self.press_drag_active = false;
        self.dragged_into_menu = false;
    }

    fn activate_entry(
        &mut self,
        entries: &[GlassMenuEntry],
        idx: usize,
    ) -> Option<MenuStepOutcome> {
        let outcome = self.nav.activate_entry(entries, idx)?;
        if matches!(&outcome, MenuStepOutcome::ActivatedLeaf(_)) {
            self.reset_closed();
        }
        Some(outcome)
    }
}

/// Liquid Glass dropdown menu with `Morph` two-shape liquid opening from its trigger,
/// single-gesture press-slide-release selection, in-place submenus, full keyboard
/// navigation (`ArrowUp`/`ArrowDown`/`ArrowLeft`/`ArrowRight`/`Home`/`End`/`Enter`/`Space`/`Escape`
/// + type-ahead), `Auto Tone` contrast, and opaque fallback.
#[derive(Clone)]
pub struct GlassMenu {
    trigger_label: String,
    trigger_child: Option<View>,
    config: MenuConfig,
    morph_config: MorphConfig,
    controlled_open: Option<bool>,
    preview_morph_progress: Option<f32>,
    focus_handle: Option<FocusHandle>,
    on_open_change: Option<Rc<dyn Fn(bool)>>,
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
            config: MenuConfig::default(),
            morph_config: MorphConfig::default(),
            controlled_open: None,
            preview_morph_progress: None,
            focus_handle: None,
            on_open_change: None,
        }
    }

    pub fn item(mut self, item: GlassMenuItem) -> Self {
        self.config.entries.push(GlassMenuEntry::Item(item));
        self
    }

    pub fn separator(mut self) -> Self {
        self.config.entries.push(GlassMenuEntry::Separator);
        self
    }

    pub fn entry(mut self, entry: impl Into<GlassMenuEntry>) -> Self {
        self.config.entries.push(entry.into());
        self
    }

    pub fn entries(mut self, entries: impl IntoIterator<Item = GlassMenuEntry>) -> Self {
        self.config.entries.extend(entries);
        self
    }

    pub const fn glass_style(mut self, style: GlassStyle) -> Self {
        self.config.style = style;
        self
    }

    /// Enables or disables glass rendering (`false` emits `0` glass primitives).
    pub const fn glass_enabled(mut self, enabled: bool) -> Self {
        self.config.glass_enabled = enabled;
        self
    }

    pub fn menu_width(mut self, width: f32) -> Result<Self, crate::LayoutConfigError> {
        self.config.set_menu_width("GlassMenu.menu_width", width)?;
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
        self.config
            .set_opaque_fill("GlassMenu.opaque_fill", color)?;
        Ok(self)
    }

    pub const fn opaque_border(mut self, border: Border) -> Self {
        self.config.opaque_border = Some(border);
        self
    }

    pub fn on_open_change(mut self, callback: impl Fn(bool) + 'static) -> Self {
        self.on_open_change = Some(Rc::new(callback));
        self
    }

    pub fn on_dismiss(mut self, callback: impl Fn() + 'static) -> Self {
        self.config.on_dismiss = Some(Rc::new(callback));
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

        let (active_entries, submenu_title) =
            resolve_submenu(&self.config.entries, &cur.nav.submenu_path);
        let has_back = !cur.nav.submenu_path.is_empty();

        let trigger_size = if cur.trigger_size.width > 1.0 && cur.trigger_size.height > 1.0 {
            cur.trigger_size
        } else {
            Size::new(136.0, 36.0)
        };
        let trigger_rect = Rect::from_min_size(Point::ZERO, trigger_size);
        let menu_h = menu_panel_height(active_entries, has_back);
        let menu_rect = Rect::from_min_size(
            Point::new(0.0, trigger_size.height + MENU_TRIGGER_GAP_DP),
            Size::new(self.config.menu_width, menu_h),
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
                default_dark: self.config.style.is_dark(),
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

        let dark = self.config.style.is_dark();
        let glass_enabled = self.config.glass_enabled && self.config.style.enabled;
        let trigger_surface = surface_or_opaque(
            self.config.style,
            glass_enabled,
            trigger_radius,
            self.config.opaque_fill,
            self.config.opaque_border,
            trigger_observed.into_child_view(),
        );

        let entries_rc = Rc::new(self.config.entries.clone());
        let on_open_change_act = self.on_open_change.clone();
        let (on_back, on_activate_index) = make_panel_callbacks(
            state.clone(),
            Rc::clone(&entries_rc),
            |s: &mut MenuRuntimeState| &mut s.nav,
            move |s| {
                s.reset_closed();
                if let Some(on_open) = &on_open_change_act {
                    on_open(false);
                }
            },
        );

        let menu_layer: View = if morph_out.mounted {
            let m_rect = morph_out.menu_shape.rect;
            let m_size = m_rect.size();
            let m_radius =
                BorderRadius::all(morph_out.menu_shape.corner_radii[0]).unwrap_or_default();
            let content = MenuPanelContent {
                entries: active_entries.to_vec(),
                submenu_title: submenu_title.map(str::to_string),
                active_index: cur.nav.active_index,
                default_dark: dark,
                opacity: morph_out.content_opacity,
                on_back,
                on_activate_index,
            };
            let menu_surface = build_menu_panel_surface(
                self.config.style,
                glass_enabled,
                m_size,
                m_radius,
                true,
                self.config.opaque_fill,
                self.config.opaque_border,
                content,
            );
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
            GlassGroup::new(self.config.style)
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
                on_dismiss: self.config.on_dismiss.clone(),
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
        if open {
            next.open = true;
        } else {
            next.reset_closed();
        }
        if let Some(cb) = &self.on_open_change {
            cb(open);
        }
        if dismissed && let Some(cb) = &self.on_dismiss {
            cb();
        }
    }

    fn activate_entry(&self, next: &mut MenuRuntimeState, idx: usize) -> Option<Rc<dyn Fn()>> {
        match next.activate_entry(&self.entries, idx)? {
            MenuStepOutcome::EnteredSubmenu => None,
            MenuStepOutcome::ActivatedLeaf(cb) => {
                if let Some(on_open) = &self.on_open_change {
                    on_open(false);
                }
                cb
            }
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

    fn hit_test(&self, point: Point, rect: Rect) -> bool {
        rect.contains(point)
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
                            let prev = next.clone();
                            let (cur_entries, _) =
                                resolve_submenu(&self.entries, &next.nav.submenu_path);
                            let has_back = !next.nav.submenu_path.is_empty();
                            let rel_y = local.y - self.menu_rect.min.y;
                            if let Ok(Some(idx)) = hit_test_menu_row(cur_entries, has_back, rel_y) {
                                if next.press_drag_active {
                                    next.dragged_into_menu = true;
                                }
                                if matches!(
                                    cur_entries.get(idx),
                                    Some(GlassMenuEntry::Item(item)) if !item.disabled
                                ) {
                                    next.nav.active_index = Some(idx);
                                }
                            }
                            let press_drag_active = next.press_drag_active;
                            if next != prev {
                                self.state.set(next);
                            }
                            if press_drag_active {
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
                                resolve_submenu(&self.entries, &next.nav.submenu_path);
                            let has_back = !next.nav.submenu_path.is_empty();
                            let rel_y = local.y - self.menu_rect.min.y;
                            match hit_test_menu_row(cur_entries, has_back, rel_y) {
                                Err(()) => {
                                    next.nav.pop_submenu();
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
                        next.nav.active_index =
                            enabled_entry_indices(&self.entries).first().copied();
                        self.state.set(next);
                        return EventHandled::Handled;
                    }
                    return EventHandled::Ignored;
                }

                match handle_menu_key(
                    &mut next.nav,
                    &self.entries,
                    key,
                    *modifiers,
                    Instant::now(),
                ) {
                    MenuKeyOutcome::Ignored => EventHandled::Ignored,
                    MenuKeyOutcome::Handled => {
                        self.state.set(next);
                        EventHandled::Handled
                    }
                    MenuKeyOutcome::Dismiss => {
                        self.set_open(&mut next, false, true);
                        self.state.set(next);
                        EventHandled::Handled
                    }
                    MenuKeyOutcome::ActivatedLeaf(cb) => {
                        next.reset_closed();
                        if let Some(on_open) = &self.on_open_change {
                            on_open(false);
                        }
                        self.state.set(next);
                        if let Some(cb) = cb {
                            cb();
                        }
                        EventHandled::Handled
                    }
                }
            }
            _ => EventHandled::Ignored,
        }
    }
}
