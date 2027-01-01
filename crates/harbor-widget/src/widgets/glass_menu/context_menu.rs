//! Secondary-click viewport-clamped anchored Liquid Glass context menu.

use super::model::{
    GlassMenuEntry, GlassMenuItem, MenuConfig, MenuNavState, menu_panel_height, resolve_submenu,
};
use super::panel::{MenuPanelContent, build_menu_panel_surface, make_panel_callbacks};
use crate::GlassStyle;
use crate::construction::{
    ChildConstructionError, Children, IntoChildView, SingleChild, WithChildren,
};
use crate::decoration::{Border, BorderRadius};
use crate::input::event::{PointerButton, PointerPhase};
use crate::input::event_ctx::EventHandled;
use crate::layout::{Point, Size};
use crate::scene::primitive::Color;
use crate::theme::ColorConfigError;
use crate::view::{BuildCx, Component, View};
use crate::widgets::{AnchoredOverlay, PointerListener, SizedBox, Stack};
use std::rc::Rc;

#[derive(Clone, Debug, Default, PartialEq)]
struct ContextMenuState {
    anchor: Option<Point>,
    nav: MenuNavState,
}

/// Secondary-click Liquid Glass context menu mounted via [`AnchoredOverlay`] so
/// it automatically flips and clamps inside viewport bounds.
#[derive(Clone)]
pub struct GlassContextMenu {
    config: MenuConfig,
    border_radius: BorderRadius,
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
            config: MenuConfig::default(),
            border_radius: BorderRadius::all(16.0).expect("valid context menu radius"),
            child: None,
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
        self.config
            .set_menu_width("GlassContextMenu.menu_width", width)?;
        Ok(self)
    }

    pub const fn border_radius(mut self, radius: BorderRadius) -> Self {
        self.border_radius = radius;
        self
    }

    pub fn opaque_fill(mut self, color: Color) -> Result<Self, ColorConfigError> {
        self.config
            .set_opaque_fill("GlassContextMenu.opaque_fill", color)?;
        Ok(self)
    }

    pub const fn opaque_border(mut self, border: Border) -> Self {
        self.config.opaque_border = Some(border);
        self
    }

    pub fn on_dismiss(mut self, callback: impl Fn() + 'static) -> Self {
        self.config.on_dismiss = Some(Rc::new(callback));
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
                    next.nav.clear();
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

        let entries_rc = Rc::new(self.config.entries.clone());
        let (active_entries, submenu_title) =
            resolve_submenu(&self.config.entries, &cur.nav.submenu_path);
        let has_back = !cur.nav.submenu_path.is_empty();
        let menu_h = menu_panel_height(active_entries, has_back);

        let st_dismiss = state.clone();
        let on_dismiss_cb = self.config.on_dismiss.clone();
        let dismiss_fn = Rc::new(move || {
            let mut next = st_dismiss.read().clone();
            next.anchor = None;
            next.nav.clear();
            st_dismiss.set(next);
            if let Some(cb) = &on_dismiss_cb {
                cb();
            }
        });

        let (on_back, on_activate) = make_panel_callbacks(
            state.clone(),
            Rc::clone(&entries_rc),
            |s: &mut ContextMenuState| &mut s.nav,
            |s| {
                s.anchor = None;
                s.nav.clear();
            },
        );

        let content = MenuPanelContent {
            entries: active_entries.to_vec(),
            submenu_title: submenu_title.map(str::to_string),
            active_index: cur.nav.active_index,
            default_dark: self.config.style.is_dark(),
            opacity: 1.0,
            on_back,
            on_activate_index: on_activate,
        };

        let panel = build_menu_panel_surface(
            self.config.style,
            self.config.glass_enabled,
            Size::new(self.config.menu_width, menu_h),
            self.border_radius,
            false,
            self.config.opaque_fill,
            self.config.opaque_border,
            content,
        );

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
