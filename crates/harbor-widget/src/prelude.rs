//! Convenience prelude for everyday UI authoring (Layer 1).
//!
//! Brings in component/macro primitives, styling and state facades, layout
//! geometry and options, animation specs, common input/effect types, and
//! user-facing widgets without exposing engine internals.
//!
//! Note: [`Key`] here is the reconciliation key ([`crate::view::Key`]), not the
//! keyboard key enum (`crate::input::event::Key` / `crate::ext::Key`).

pub use crate::animation::{
    AnimatedValue, Curve, Morph, MorphConfig, MorphInput, MorphOutput, MorphShape, Presence,
    SpringSpec, TransitionSpec, band, soft,
};
pub use crate::construction::{ComponentExt, IntoChildView, Keyed, WithChildren};
pub use crate::effects::{CursorEffect, CursorShape};
pub use crate::input::event::Modifiers;
pub use crate::input::event_ctx::{EventCtx, EventHandled};
pub use crate::layout::{
    Alignment2D, CrossAxisAlignment, FlexFit, Insets, Point, PositionAlignment, Rect, Size,
};
pub use crate::state::*;
pub use crate::style::*;
pub use crate::view::{BuildCx, Component, Key, View};
pub use crate::widgets::controls::*;
pub use crate::widgets::display::*;
pub use crate::widgets::input::*;
pub use crate::widgets::layout::*;
pub use crate::widgets::overlay::*;
pub use harbor_widget_macros::view;
