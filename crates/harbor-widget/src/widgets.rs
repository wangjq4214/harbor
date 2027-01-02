pub mod action_handler;
pub mod align;
pub mod anchored_overlay;
pub mod backdrop_filter;
pub mod badge;
pub mod button;
pub mod checkbox;
pub mod column;
pub mod constrained_box;
mod control_surface;
pub mod decorated_box;
pub mod disclosure;
pub mod drag_recognizer;
pub mod editable_text;
pub mod external_surface;
pub mod flex;
pub mod flexible;
pub mod focus;
pub mod focus_scope;
pub mod form_field;
pub mod glass_button;
pub mod glass_group;
pub mod glass_highlight;
pub mod glass_menu;
pub mod glass_pad;
pub mod glass_segmented;
pub mod glass_slider;
pub mod glass_surface;
pub mod glass_switch;
pub mod glass_tab_bar;
pub mod glass_toolbar;
pub mod icon;
pub mod icon_button;
pub mod ignore_pointer;
pub mod interactive_region;
pub mod keycap;
pub mod layout_observer;
pub mod line_numbered_text_view;
pub mod menu;
pub mod modal_barrier;
pub mod modal_overlay;
pub mod mouse_region;
pub mod notification_card;
pub mod overflow_box;
mod overlay_shell;
pub mod pad;
pub mod padding;
pub mod pointer_listener;
pub mod portal;
pub mod progressive_blur;
pub mod row;
pub mod scroll_view;
pub mod segmented_control;
pub mod selectable_text;
pub mod separator;
pub mod shortcut_map;
pub mod sized_box;
pub mod slider;
pub mod split_pane;
pub mod stack;
pub mod switch;
pub mod tab_bar;
pub mod text_field;
pub mod text_label;
pub mod theme;
pub mod toolbar;
pub mod tooltip;
pub mod transform;
pub mod virtual_list;

pub use controls::*;
pub use display::*;
pub use drag_recognizer::DEFAULT_DRAG_THRESHOLD_DP;
pub use external_surface::ExternalSurface;
pub use input::*;
pub use interactive_region::CONTENT_SLOT_KEY;
pub use layout::*;
pub use overlay::*;
pub use scroll_view::DEFAULT_SCROLL_LINE_STEP;

/// Layout containers, sizing wrappers, flex primitives, split panes, and layout observation.
pub mod layout {
    pub use super::align::Align;
    pub use super::column::Column;
    pub use super::constrained_box::ConstrainedBox;
    pub use super::flex::{Axis, Flex, FlexOptions, MainAxisAlignment};
    pub use super::flexible::{Expanded, Flexible, Spacer};
    pub use super::layout_observer::{LayoutChangedCallback, LayoutObserver};
    pub use super::overflow_box::OverflowBox;
    pub use super::padding::Padding;
    pub use super::row::Row;
    pub use super::sized_box::SizedBox;
    pub use super::split_pane::{SplitAxis, SplitController, SplitPane};
    pub use super::stack::Stack;
}

/// Visual presentation, decoration, backdrop material, text display, and theme scoping.
pub mod display {
    pub use super::backdrop_filter::BackdropFilter;
    pub use super::badge::Badge;
    pub use super::decorated_box::DecoratedBox;
    pub use super::glass_group::GlassGroup;
    pub use super::glass_highlight::{GlassHighlight, GlassHighlightController};
    pub use super::glass_surface::GlassSurface;
    pub use super::icon::Icon;
    pub use super::keycap::{Keycap, ShortcutBadge};
    pub use super::line_numbered_text_view::LineNumberedTextView;
    pub use super::progressive_blur::ProgressiveBlur;
    pub use super::selectable_text::SelectableText;
    pub use super::separator::Separator;
    pub use super::text_label::TextLabel;
    pub use super::theme::ThemeProvider;
    pub use super::transform::{LensContentCapture, Transform};
}

/// Interactive controls, text inputs, menus, and form composition.
pub mod controls {
    pub use super::button::Button;
    pub use super::checkbox::Checkbox;
    pub use super::disclosure::Disclosure;
    pub use super::editable_text::{EditableText, VerticalDirection};
    pub use super::form_field::FormField;
    pub use super::glass_button::{GlassButton, GlassButtonShape};
    pub use super::glass_menu::{GlassContextMenu, GlassMenu, GlassMenuEntry, GlassMenuItem};
    pub use super::glass_pad::GlassPad;
    pub use super::glass_segmented::GlassSegmentedControl;
    pub use super::glass_slider::GlassSlider;
    pub use super::glass_switch::GlassSwitch;
    pub use super::glass_tab_bar::{GlassTabBar, GlassTabItem};
    pub use super::glass_toolbar::{GlassToolbar, GlassToolbarSeparator, GlassToolbarSpacer};
    pub use super::icon_button::IconButton;
    pub use super::menu::{Menu, MenuEntry, MenuItem};
    pub use super::pad::Pad;
    pub use super::segmented_control::SegmentedControl;
    pub use super::slider::Slider;
    pub use super::switch::Switch;
    pub use super::tab_bar::{TabBar, TabItem};
    pub use super::text_field::TextField;
    pub use super::toolbar::{Toolbar, ToolbarSeparator, ToolbarSpacer};
}

/// Focus management, pointer/gesture regions, shortcuts, and action dispatch.
pub mod input {
    pub use super::action_handler::{ActionHandler, ActionOutcome};
    pub use super::drag_recognizer::DragRecognizer;
    pub use super::focus::{Focus, FocusHandle};
    pub use super::focus_scope::FocusScope;
    pub use super::ignore_pointer::IgnorePointer;
    pub use super::interactive_region::{InteractionState, InteractiveRegion};
    pub use super::mouse_region::MouseRegion;
    pub use super::pointer_listener::PointerListener;
    pub use super::shortcut_map::{KeyChord, ShortcutMap};
}

/// Portals, modal/anchored overlays, tooltips, notifications, scrolling, and virtualization.
pub mod overlay {
    pub use super::anchored_overlay::{AnchoredOverlay, OverlayAnchor};
    pub use super::modal_barrier::ModalBarrier;
    pub use super::modal_overlay::ModalOverlay;
    pub use super::notification_card::NotificationCard;
    pub use super::portal::Portal;
    pub use super::scroll_view::{ScrollController, ScrollMetrics, ScrollView};
    pub use super::tooltip::Tooltip;
    pub use super::virtual_list::VirtualList;
}
