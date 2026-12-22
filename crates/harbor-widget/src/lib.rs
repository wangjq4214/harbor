#[cfg(test)]
#[path = "../../../tests/support/gpu.rs"]
mod test_gpu;

pub mod animation;
pub use animation::{AnimatedValue, Curve, Presence, SpringSpec, TransitionSpec};
pub mod construction;
pub use construction::{
    AcceptsChildCount, ChildCardinality, ChildConstructionError, Children, ComponentExt,
    IntoChildView, Keyed, MultiChild, SingleChild, WithChildren, with_static_children,
};
pub use harbor_widget_macros::view;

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
pub mod fiber;
pub mod input;
pub mod layout;
pub mod renderer;
pub mod runtime;
pub mod scene;
pub mod store;
pub use store::{Dispatcher, Store};
pub mod signal;
pub mod text;
pub mod text_editing;
pub use text_editing::{TextEditingController, TextEditingValue, TextSelection};
pub mod theme;
pub mod view;
pub use view::{BuildCx, Component, View};
pub mod widgets;
pub use layout::{
    Alignment2D, CrossAxisAlignment, FlexFit, Insets, LayoutConfigError, PositionAlignment,
};
pub use theme::{
    AppearanceError, ColorConfigError, ControlBackdrop, ControlColors, ControlStyle,
    ControlVisualState, Theme,
};
pub use widgets::backdrop_filter::{
    BackdropFilter, BackdropMaterial, BackdropRim, BackdropTone, EdgeRefraction,
};
pub use widgets::decorated_box::DecoratedBox;
pub use widgets::{
    ActionHandler, ActionOutcome, AnchoredOverlay, Axis, Badge, Button, CONTENT_SLOT_KEY, Column,
    ConstrainedBox, DEFAULT_DRAG_THRESHOLD_DP, DEFAULT_SCROLL_LINE_STEP, Disclosure,
    DragRecognizer, Expanded, ExternalSurface, Flex, FlexOptions, Flexible, Focus, FocusHandle,
    FocusScope, FormField, Icon, IconButton, InteractionState, InteractiveRegion, KeyChord, Keycap,
    LayoutChangedCallback, LayoutObserver, LineNumberedTextView, MainAxisAlignment, Menu,
    MenuEntry, MenuItem, ModalBarrier, ModalOverlay, MouseRegion, NotificationCard, OverlayAnchor,
    PointerListener, Portal, Row, ScrollController, ScrollMetrics, ScrollView, SelectableText,
    Separator, ShortcutBadge, ShortcutMap, Spacer, SplitAxis, SplitController, SplitPane, Stack,
    TextLabel, ThemeProvider, Tooltip, VirtualList,
};
pub use widgets::{Checkbox, EditableText, SegmentedControl, TextField, VerticalDirection};
pub use widgets::{align::Align, padding::Padding, sized_box::SizedBox};

#[cfg(feature = "winit")]
pub mod winit;
