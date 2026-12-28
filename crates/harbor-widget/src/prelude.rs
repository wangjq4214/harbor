//! Convenience prelude for everyday UI authoring (Layer 1).
//!
//! Brings in component/macro primitives, styling and state facades, layout
//! geometry and options, animation specs, common input/effect types, and
//! user-facing widgets without exposing engine internals.
//!
//! Note: [`Key`] here is the reconciliation key ([`crate::view::Key`]), not the
//! keyboard key enum (`crate::input::event::Key` / `crate::ext::Key`).

pub use crate::animation::{
    AnimatedValue, Curve, Presence, SpringSpec, TransitionSpec, band, soft,
};
pub use crate::construction::{ComponentExt, IntoChildView, Keyed, WithChildren};
pub use crate::effects::{CursorEffect, CursorShape};
pub use crate::error::ConfigError;
pub use crate::input::event::Modifiers;
pub use crate::input::event_ctx::{EventCtx, EventHandled};
pub use crate::layout::{
    Alignment2D, CrossAxisAlignment, FlexFit, Insets, Point, PositionAlignment, Rect, Size,
};
pub use crate::state::{
    Dispatcher, Signal, Store, TextEditingController, TextEditingValue, TextSelection,
};
pub use crate::style::{
    AppearanceError, BackdropMaterial, BackdropRim, BackdropTone, Border, BorderRadius,
    BoxDecoration, BoxShadow, ClipBehavior, Color, ColorConfigError, ColorMatrix3x4,
    ControlBackdrop, ControlColors, ControlStyle, ControlVisualState, DecorationError,
    EdgeRefraction, GlassAppearanceMode, GlassGlow, GlassMaterial, GlassOutset, GlassRecipe,
    GlassShape, GlassSpec, GlassTone, GradientError, GradientStop, LensContentSpec, LinearGradient,
    LucideIcon, MAX_GLASS_SHAPES, NormalizedBorderRadius, Paint, Theme, TooltipStyle,
    VisualTransform,
};
pub use crate::view::{BuildCx, Component, Key, View};
pub use crate::widgets::{
    ActionHandler, ActionOutcome, Align, AnchoredOverlay, Axis, BackdropFilter, Badge, Button,
    Checkbox, Column, ConstrainedBox, DecoratedBox, Disclosure, DragRecognizer, EditableText,
    Expanded, Flex, FlexOptions, Flexible, Focus, FocusHandle, FocusScope, FormField, GlassButton,
    GlassButtonShape, GlassContextMenu, GlassGroup, GlassHighlight, GlassHighlightController,
    GlassMenu, GlassMenuEntry, GlassMenuItem, GlassPad, GlassSegmentedControl, GlassSlider,
    GlassSurface, GlassSwitch, GlassTabBar, GlassTabItem, GlassToolbar, GlassToolbarSeparator,
    GlassToolbarSpacer, Icon, IconButton, InteractionState, InteractiveRegion, KeyChord, Keycap,
    LayoutChangedCallback, LayoutObserver, LensContentCapture, LineNumberedTextView,
    MainAxisAlignment, Menu, MenuEntry, MenuItem, ModalBarrier, ModalOverlay, MouseRegion,
    NotificationCard, OverflowBox, OverlayAnchor, Padding, PointerListener, Portal,
    ProgressiveBlur, Row, ScrollController, ScrollMetrics, ScrollView, SegmentedControl,
    SelectableText, Separator, ShortcutBadge, ShortcutMap, SizedBox, Spacer, SplitAxis,
    SplitController, SplitPane, Stack, TextField, TextLabel, ThemeProvider, Tooltip, Transform,
    VerticalDirection, VirtualList,
};
pub use harbor_widget_macros::view;
