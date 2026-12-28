//! Reusable `GlassTabBar` with drag-lifted `Lens`, `uContent` label/icon
//! magnification + chromatic fringe, `Drift` velocity stretch, end-of-bar
//! rubber-banding (`band`), keyboard navigation, and opaque fallback.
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
use crate::construction::IntoChildView;
use crate::decoration::{Border, BorderRadius};
use crate::glass::{GlassMaterial, Lens, LensConfig, LensInput, PointerKind};
use crate::layout::{Point, Size};
use crate::scene::primitive::Color;
use crate::theme::ColorConfigError;
use crate::view::{BuildCx, Component, View};
use crate::widgets::glass_surface::{
    GlassLensHandle, focus_ring_frame, surface_or_opaque, tone_foreground, tone_muted_foreground,
};
use crate::widgets::tab_bar::{
    BAR_TRACK_PADDING_DP, BarInteractionState, BarInteractive, BarSlot, BarSlotsRow, TabItem,
    rubber_band_center_x, slot_center_x,
};
use crate::widgets::{FocusHandle, LayoutObserver, LensContentCapture, SizedBox, Stack};
use std::rc::Rc;

/// Tab item descriptor for [`GlassTabBar`].
pub type GlassTabItem = TabItem;

/// Horizontal Liquid Glass tab bar with drag-lifted `Lens` active capsule,
/// `uContent` label/icon refraction + RGB fringe, end-of-bar rubber-banding,
/// keyboard navigation (`ArrowLeft`/`ArrowRight`/`Home`/`End`), and opaque fallback.
#[derive(Clone)]
pub struct GlassTabBar {
    items: Vec<GlassTabItem>,
    selected: String,
    style: GlassStyle,
    glass_enabled: bool,
    height: f32,
    disabled: bool,
    preview_lifted: bool,
    focus_handle: Option<FocusHandle>,
    pointer_kind: PointerKind,
    opaque_fill: Option<Color>,
    opaque_border: Option<Border>,
    on_select: Option<Rc<dyn Fn(String)>>,
}

impl GlassTabBar {
    pub fn new(items: impl IntoIterator<Item = GlassTabItem>, selected: impl Into<String>) -> Self {
        let mut unique = Vec::new();
        for item in items {
            if !unique
                .iter()
                .any(|existing: &GlassTabItem| existing.id == item.id)
            {
                unique.push(item);
            }
        }
        Self {
            items: unique,
            selected: selected.into(),
            style: GlassStyle::regular().dark(true),
            glass_enabled: true,
            height: 46.0,
            disabled: false,
            preview_lifted: false,
            focus_handle: None,
            pointer_kind: PointerKind::Mouse,
            opaque_fill: None,
            opaque_border: None,
            on_select: None,
        }
    }

    /// Emits the selected tab ID when the user clicks, drags and releases, or navigates by keyboard.
    pub fn on_select(mut self, callback: impl Fn(String) + 'static) -> Self {
        self.on_select = Some(Rc::new(callback));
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

    pub fn height(mut self, height: f32) -> Result<Self, crate::LayoutConfigError> {
        crate::layout::configuration::validate_scalar("GlassTabBar.height", height)?;
        self.height = height.max(28.0);
        Ok(self)
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Forces the active tab capsule into its lifted `Lens` state (useful for previews and GPU tests).
    pub const fn preview_lifted(mut self, lifted: bool) -> Self {
        self.preview_lifted = lifted;
        self
    }

    pub const fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus_handle = Some(handle);
        self
    }

    pub fn opaque_fill(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("GlassTabBar.opaque_fill", color)?;
        self.opaque_fill = Some(color);
        Ok(self)
    }

    pub const fn opaque_border(mut self, border: Border) -> Self {
        self.opaque_border = Some(border);
        self
    }
}

pub(crate) struct GlassBarConfig<'a> {
    pub items: &'a [TabItem],
    pub selected_id: &'a str,
    pub style: GlassStyle,
    pub glass_enabled: bool,
    pub height: f32,
    pub default_slot_width: f32,
    pub min_rest_height: f32,
    pub min_rest_width: f32,
    pub min_lifted_width: f32,
    pub lifted_extra_width: f32,
    pub disabled: bool,
    pub preview_lifted: bool,
    pub focus_handle: Option<FocusHandle>,
    pub pointer_kind: PointerKind,
    pub opaque_fill: Option<Color>,
    pub opaque_border: Option<Border>,
    pub on_select: Option<Rc<dyn Fn(String)>>,
}

/// Shared Liquid Glass single-select pill bar assembly used by [`GlassTabBar`] and
/// [`GlassSegmentedControl`](crate::widgets::GlassSegmentedControl).
pub(crate) fn build_glass_bar(cx: &mut BuildCx, cfg: GlassBarConfig<'_>) -> View {
    let state = cx.use_state(BarInteractionState::default);
    cx.track(&state);
    let cur = *state.read();

    let count = cfg.items.len();
    let selected_index = cfg.items.iter().position(|it| it.id == cfg.selected_id);
    let active_index = selected_index.unwrap_or(0);

    let track_w = if cur.track_size.width > 1.0 {
        cur.track_size.width
    } else {
        (count.max(1) as f32) * cfg.default_slot_width + 2.0 * BAR_TRACK_PADDING_DP
    };
    let track_h = cfg.height;
    let inner_w = (track_w - 2.0 * BAR_TRACK_PADDING_DP).max(1.0);
    let slot_w = if count > 0 {
        inner_w / count as f32
    } else {
        inner_w
    };
    let rest_h = (track_h - 2.0 * BAR_TRACK_PADDING_DP).max(cfg.min_rest_height);
    let lifted_w = (slot_w + cfg.lifted_extra_width).min(track_w);
    let lifted_h = rest_h + 6.0;

    let target_cx = if let Some(local_x) = cur.drag_local_x {
        rubber_band_center_x(track_w, count, local_x)
    } else {
        slot_center_x(track_w, count, active_index)
    };
    let target_center = Point::new(target_cx, track_h * 0.5);
    let lifted = !cfg.disabled && (cur.pressed || cfg.preview_lifted);

    let dark = cfg.style.is_dark();
    let glass_enabled = cfg.glass_enabled && cfg.style.enabled;
    let lens_out = Lens::use_motion(
        cx,
        LensConfig {
            lifted_material: GlassMaterial::Lens,
            dark,
            rest_size: Size::new(slot_w.max(cfg.min_rest_width), rest_h),
            lifted_size: Size::new(lifted_w.max(cfg.min_lifted_width), lifted_h),
            rest_radius: rest_h * 0.5,
            lifted_radius: lifted_h * 0.5,
            ..LensConfig::default()
        },
        LensInput {
            lifted,
            target_center,
            pointer_kind: cfg.pointer_kind,
            acceleration: None,
        },
    );

    let track_radius = BorderRadius::all(track_h * 0.5).expect("valid bar radius");
    let theme = cx.theme();
    let focus_ring = theme.button.focus_ring;

    let slots_row = BarSlotsRow {
        items: cfg.items.to_vec(),
        selected_index,
        active_fg: tone_foreground(cx, dark),
        idle_fg: tone_muted_foreground(cx, dark),
        bar_disabled: cfg.disabled,
        height: track_h,
    }
    .into_child_view();

    let lens_left = (lens_out.center.x - lens_out.size.width * 0.5).max(0.0);
    let lens_top = (lens_out.center.y - lens_out.size.height * 0.5).max(0.0);
    let content_layer: View = if count == 0 {
        slots_row
    } else {
        let pill_fill = if cfg.disabled {
            theme.button.disabled.background
        } else {
            theme.button.selected.background
        };
        let pill_border =
            Border::all(theme.button.selected.border, 1.0).expect("valid pill border");
        let lens_handle = GlassLensHandle {
            output: lens_out,
            position: Point::new(lens_left, lens_top),
            material: GlassMaterial::Lens,
            tint: cfg.style.tint,
            dark,
            glass_enabled,
            disabled: cfg.disabled,
            rest_disc_alpha: None,
            opaque_fill: pill_fill,
            opaque_border: pill_border,
        }
        .into_view();

        if glass_enabled {
            LensContentCapture::new()
                .child(Stack::new().push_child(slots_row).push_child(lens_handle))
                .into_child_view()
        } else {
            Stack::new()
                .push_child(lens_handle)
                .push_child(slots_row)
                .into_child_view()
        }
    };

    let track_box = SizedBox::height(track_h)
        .expect("valid bar height")
        .child(content_layer);

    let track_surface = if glass_enabled {
        let glass = surface_or_opaque(
            cfg.style,
            true,
            track_radius,
            cfg.opaque_fill,
            cfg.opaque_border,
            track_box.into_child_view(),
        );
        focus_ring_frame(cur.focused, focus_ring, track_radius, glass)
    } else {
        let focused_border = cur
            .focused
            .then(|| Border::all(focus_ring, 2.0).expect("valid focus ring"));
        surface_or_opaque(
            cfg.style,
            false,
            track_radius,
            cfg.opaque_fill,
            focused_border.or(cfg.opaque_border),
            track_box.into_child_view(),
        )
    };

    let st_layout = state.clone();
    let observed = LayoutObserver::new(move |rect| {
        let mut next = *st_layout.read();
        if next.track_size != rect.size() {
            next.track_size = rect.size();
            st_layout.set(next);
        }
    })
    .child(track_surface);

    View::new(
        BarInteractive {
            state,
            slots: cfg
                .items
                .iter()
                .map(|it| BarSlot {
                    id: it.id.clone(),
                    disabled: it.disabled,
                })
                .collect(),
            selected_index: active_index,
            disabled: cfg.disabled,
            focus_handle: cfg.focus_handle,
            on_select: cfg.on_select,
        },
        vec![observed.into_child_view()],
        None,
    )
}

impl Component for GlassTabBar {
    fn build(&self, cx: &mut BuildCx) -> View {
        build_glass_bar(
            cx,
            GlassBarConfig {
                items: &self.items,
                selected_id: &self.selected,
                style: self.style,
                glass_enabled: self.glass_enabled,
                height: self.height,
                default_slot_width: 104.0,
                min_rest_height: 18.0,
                min_rest_width: 16.0,
                min_lifted_width: 20.0,
                lifted_extra_width: 12.0,
                disabled: self.disabled,
                preview_lifted: self.preview_lifted,
                focus_handle: self.focus_handle,
                pointer_kind: self.pointer_kind,
                opaque_fill: self.opaque_fill,
                opaque_border: self.opaque_border,
                on_select: self.on_select.clone(),
            },
        )
    }
}
