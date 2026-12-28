//! Reusable `GlassSegmentedControl` with drag-lifted `Lens`, `uContent` label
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
use crate::decoration::Border;
use crate::glass::PointerKind;
use crate::scene::primitive::Color;
use crate::theme::ColorConfigError;
use crate::view::{BuildCx, Component, View};
use crate::widgets::FocusHandle;
use crate::widgets::glass_tab_bar::{GlassBarConfig, build_glass_bar};
use crate::widgets::tab_bar::TabItem;
use std::rc::Rc;

/// Caller-controlled Liquid Glass segmented control with drag-lifted `Lens`,
/// `uContent` label refraction/fringe, end-of-bar rubber-banding, keyboard
/// navigation (`ArrowLeft`/`ArrowRight`/`Home`/`End`), and opaque fallback.
#[derive(Clone)]
pub struct GlassSegmentedControl {
    choices: Vec<(String, String)>,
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
    on_change: Option<Rc<dyn Fn(String)>>,
}

impl GlassSegmentedControl {
    /// Creates a `GlassSegmentedControl` from `(value, label)` pairs and the active `selected` value.
    pub fn new(choices: impl IntoIterator<Item = (String, String)>, selected: String) -> Self {
        let mut unique = Vec::new();
        for (value, label) in choices {
            if !unique.iter().any(|(existing, _)| existing == &value) {
                unique.push((value, label));
            }
        }
        Self {
            choices: unique,
            selected,
            style: GlassStyle::regular().dark(true),
            glass_enabled: true,
            height: 40.0,
            disabled: false,
            preview_lifted: false,
            focus_handle: None,
            pointer_kind: PointerKind::Mouse,
            opaque_fill: None,
            opaque_border: None,
            on_change: None,
        }
    }

    /// Emits selection intent when the user clicks, drags and releases, or navigates by keyboard.
    pub fn on_change(mut self, callback: impl Fn(String) + 'static) -> Self {
        self.on_change = Some(Rc::new(callback));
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
        crate::layout::configuration::validate_scalar("GlassSegmentedControl.height", height)?;
        self.height = height.max(24.0);
        Ok(self)
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Forces the active pill into its lifted `Lens` state (useful for previews and GPU tests).
    pub const fn preview_lifted(mut self, lifted: bool) -> Self {
        self.preview_lifted = lifted;
        self
    }

    pub const fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus_handle = Some(handle);
        self
    }

    pub fn opaque_fill(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("GlassSegmentedControl.opaque_fill", color)?;
        self.opaque_fill = Some(color);
        Ok(self)
    }

    pub const fn opaque_border(mut self, border: Border) -> Self {
        self.opaque_border = Some(border);
        self
    }
}

impl Component for GlassSegmentedControl {
    fn build(&self, cx: &mut BuildCx) -> View {
        let items: Vec<TabItem> = self
            .choices
            .iter()
            .map(|(value, label)| TabItem::new(value.clone(), label.clone()))
            .collect();
        build_glass_bar(
            cx,
            GlassBarConfig {
                items: &items,
                selected_id: &self.selected,
                style: self.style,
                glass_enabled: self.glass_enabled,
                height: self.height,
                default_slot_width: 88.0,
                min_rest_height: 16.0,
                min_rest_width: 12.0,
                min_lifted_width: 16.0,
                lifted_extra_width: 10.0,
                disabled: self.disabled,
                preview_lifted: self.preview_lifted,
                focus_handle: self.focus_handle,
                pointer_kind: self.pointer_kind,
                opaque_fill: self.opaque_fill,
                opaque_border: self.opaque_border,
                on_select: self.on_change.clone(),
            },
        )
    }
}
