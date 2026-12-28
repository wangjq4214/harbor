//! Declarative Rust/wgpu UI runtime organized into three public API layers:
//!
//! - **Layer 1 (UI Authoring):** [`prelude`], [`style`], [`state`], [`layout`],
//!   [`animation`], and [`widgets`] (categorized under `widgets::{layout, display, controls, input, overlay}`).
//! - **Layer 2 (Custom Widgets & External Surfaces):** [`ext`].
//! - **Layer 3 (Host & Runtime):** [`runtime`], [`effects`], and feature-gated `winit`.
//!
//! Lower-level modules ([`fiber`], [`scene`], [`renderer`]) remain available
//! primarily for runtime diagnostics, host integration, and tests; prefer the
//! layered facades above for application UI code.

#[cfg(test)]
#[path = "../../../tests/support/gpu.rs"]
mod test_gpu;

pub mod animation;
pub use animation::{AnimatedValue, Curve, Presence, SpringSpec, TransitionSpec, band, soft};
pub mod construction;
pub use construction::{
    AcceptsChildCount, ChildCardinality, ChildConstructionError, Children, ComponentExt,
    IntoChildView, Keyed, MultiChild, SingleChild, WithChildren, with_static_children,
};
pub use harbor_widget_macros::view;

/// Internal helpers used by `benches/` to time individual pipeline stages.
#[doc(hidden)]
pub mod __bench {
    pub fn offscreen_vram_bytes(runtime: &crate::runtime::Runtime) -> u64 {
        runtime.bench_offscreen_vram_bytes()
    }

    pub fn reconcile_only(runtime: &mut crate::runtime::Runtime) {
        runtime.bench_reconcile_only();
    }

    pub fn layout_only(runtime: &mut crate::runtime::Runtime) {
        runtime.bench_layout_only();
    }

    pub fn paint_only(runtime: &mut crate::runtime::Runtime) -> Vec<crate::scene::SceneItem> {
        runtime.bench_paint_only()
    }

    pub fn scene_coalesce(
        mut first: crate::scene::SceneDelta,
        second: crate::scene::SceneDelta,
    ) -> crate::scene::SceneDelta {
        first.coalesce(second);
        first
    }
}

/// Public construction helpers consumed by generated view code.
#[doc(hidden)]
pub mod __macro_support {
    pub use crate::construction::resolve_node;
    pub use crate::construction::{
        AcceptsChildCount, ChildCardinality, ChildConstructionError, Children, ComponentExt,
        IntoChildView, Keyed, MultiChild, SingleChild, WithChildren, with_static_children,
    };
    pub use crate::view::Component;
}

pub mod icon;
pub use icon::LucideIcon;
pub mod paint;
pub use paint::{GradientError, GradientStop, LinearGradient, Paint};
pub mod decoration;
pub use decoration::{
    Border, BorderRadius, BoxDecoration, BoxShadow, ClipBehavior, DecorationError,
    NormalizedBorderRadius,
};

pub mod effects;
pub use effects::{
    ClipboardEffect, ControlFlowEffect, CursorEffect, CursorShape, ExternalInvalidation, ImeEffect,
    RuntimeEffects,
};
pub mod error;
pub use error::ConfigError;
pub mod ext;
pub mod fiber;
pub mod glass;
pub use glass::{
    AUTO_TONE_MAX_SHORTEST_SIDE_DP, AUTO_TONE_TRANSITION_SECS, ColorMatrix3x4,
    DEFAULT_PROGRESSIVE_BLUR_RADIUS, GlassAppearanceMode, GlassGlow, GlassMaterial, GlassOutset,
    GlassRecipe, GlassRecipeCache, GlassShape, GlassSpec, GlassTone, LensContentSpec,
    MAX_GLASS_SHAPES, mix_recipes, outset, reach, tint_matrix, tone_matrix, union_shape_bounds,
};
pub mod input;
pub use input::event::Modifiers;
pub use input::event_ctx::{EventCtx, EventHandled};
pub mod layout;
pub mod prelude;
pub mod renderer;
pub mod runtime;
pub mod scene;
pub use scene::VisualTransform;
pub use scene::primitive::Color;
pub mod state;
pub mod store;
pub use store::{Dispatcher, Store};
pub mod signal;
pub use signal::Signal;
pub mod style;
pub mod text;
pub mod text_editing;
pub use text_editing::{TextEditingController, TextEditingValue, TextSelection};
pub mod theme;
pub mod view;
pub use view::{BuildCx, Component, Key, View};
pub mod widgets;
pub use layout::{
    Alignment2D, CrossAxisAlignment, FlexFit, Insets, LayoutConfigError, Point, PositionAlignment,
    Rect, Size,
};
pub use theme::{
    AppearanceError, ColorConfigError, ControlBackdrop, ControlColors, ControlStyle,
    ControlVisualState, Theme, TooltipStyle,
};
pub use widgets::backdrop_filter::{
    BackdropFilter, BackdropMaterial, BackdropRim, BackdropTone, EdgeRefraction,
};
pub use widgets::decorated_box::DecoratedBox;
pub use widgets::{
    ActionHandler, ActionOutcome, AnchoredOverlay, Axis, Badge, Button, CONTENT_SLOT_KEY, Column,
    ConstrainedBox, DEFAULT_DRAG_THRESHOLD_DP, DEFAULT_SCROLL_LINE_STEP, Disclosure,
    DragRecognizer, Expanded, ExternalSurface, Flex, FlexOptions, Flexible, Focus, FocusHandle,
    FocusScope, FormField, GlassButton, GlassButtonShape, GlassContextMenu, GlassGroup,
    GlassHighlight, GlassHighlightController, GlassMenu, GlassMenuEntry, GlassMenuItem, GlassPad,
    GlassSegmentedControl, GlassSlider, GlassSurface, GlassSwitch, GlassTabBar, GlassTabItem,
    GlassToolbar, GlassToolbarSeparator, GlassToolbarSpacer, Icon, IconButton, InteractionState,
    InteractiveRegion, KeyChord, Keycap, LayoutChangedCallback, LayoutObserver, LensContentCapture,
    LineNumberedTextView, MainAxisAlignment, Menu, MenuEntry, MenuItem, ModalBarrier, ModalOverlay,
    MouseRegion, NotificationCard, OverflowBox, OverlayAnchor, PointerListener, Portal,
    ProgressiveBlur, Row, ScrollController, ScrollMetrics, ScrollView, SelectableText, Separator,
    ShortcutBadge, ShortcutMap, Spacer, SplitAxis, SplitController, SplitPane, Stack, TextLabel,
    ThemeProvider, Tooltip, Transform, VirtualList,
};
pub use widgets::{Checkbox, EditableText, SegmentedControl, TextField, VerticalDirection};
pub use widgets::{align::Align, padding::Padding, sized_box::SizedBox};

#[cfg(feature = "winit")]
pub mod winit;
