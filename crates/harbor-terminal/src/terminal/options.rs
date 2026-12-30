use crate::events;
use crate::model::{self, TerminalSize};
use crate::types::TerminalAppearance;

use super::Terminal;

/// Builder-style configuration for constructing a [`Terminal`] without post-creation ordering traps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerminalOptions {
    pub(super) appearance: TerminalAppearance,
    pub(super) history: harbor_config::HistoryLimits,
    pub(super) cursor_shape: model::CursorShape,
    pub(super) cursor_blink: bool,
    pub(super) clipboard_delivery: events::ClipboardDelivery,
    pub(super) backdrop_available: bool,
    pub(super) host_driven_resize: bool,
}

impl Default for TerminalOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalOptions {
    /// Creates default terminal options matching [`Terminal::new_headless`].
    pub fn new() -> Self {
        Self {
            appearance: TerminalAppearance::from_palette(harbor_config::Palette::default()),
            history: harbor_config::HistoryLimits::default(),
            cursor_shape: model::CursorShape::Block,
            cursor_blink: true,
            clipboard_delivery: events::ClipboardDelivery::Latest,
            backdrop_available: false,
            host_driven_resize: false,
        }
    }

    pub const fn cursor_shape(mut self, shape: model::CursorShape) -> Self {
        self.cursor_shape = shape;
        self
    }

    pub const fn cursor_blink(mut self, blink: bool) -> Self {
        self.cursor_blink = blink;
        self
    }

    pub const fn appearance(mut self, appearance: TerminalAppearance) -> Self {
        self.appearance = appearance;
        self
    }

    pub const fn history(mut self, history: harbor_config::HistoryLimits) -> Self {
        self.history = history;
        self
    }

    pub const fn clipboard_delivery(mut self, delivery: events::ClipboardDelivery) -> Self {
        self.clipboard_delivery = delivery;
        self
    }

    pub const fn backdrop_available(mut self, available: bool) -> Self {
        self.backdrop_available = available;
        self
    }

    pub const fn host_driven_resize(mut self, enabled: bool) -> Self {
        self.host_driven_resize = enabled;
        self
    }
}

/// Fluent builder for constructing a [`Terminal`] with explicit size and startup policy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerminalBuilder {
    pub(super) size: TerminalSize,
    pub(super) options: TerminalOptions,
}

impl TerminalBuilder {
    /// Creates a builder targeting `size` with default startup options.
    pub fn new(size: TerminalSize) -> Self {
        Self {
            size,
            options: TerminalOptions::new(),
        }
    }

    pub const fn appearance(mut self, appearance: TerminalAppearance) -> Self {
        self.options = self.options.appearance(appearance);
        self
    }

    pub const fn history(mut self, history: harbor_config::HistoryLimits) -> Self {
        self.options = self.options.history(history);
        self
    }

    pub const fn cursor_shape(mut self, shape: model::CursorShape) -> Self {
        self.options = self.options.cursor_shape(shape);
        self
    }

    pub const fn cursor_blink(mut self, blink: bool) -> Self {
        self.options = self.options.cursor_blink(blink);
        self
    }

    pub const fn clipboard_delivery(mut self, delivery: events::ClipboardDelivery) -> Self {
        self.options = self.options.clipboard_delivery(delivery);
        self
    }

    pub const fn backdrop_available(mut self, available: bool) -> Self {
        self.options = self.options.backdrop_available(available);
        self
    }

    pub const fn host_driven_resize(mut self, enabled: bool) -> Self {
        self.options = self.options.host_driven_resize(enabled);
        self
    }

    /// Builds a headless [`Terminal`] with all configured startup policies applied.
    pub fn build(self) -> Terminal {
        Terminal::with_options(self.size.rows, self.size.cols, self.options)
    }
}
