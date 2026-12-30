//! Extension API for custom widget leaves and external renderer surfaces (Layer 2).
//!
//! Ordinary UI composition should prefer [`crate::prelude`], [`crate::style`],
//! [`crate::state`], and [`crate::widgets`]. Reach for this module when
//! implementing [`PrimitiveLeaf`], embedding an external renderer via
//! [`ExternalSurface`], or handling routed input events and low-level text or
//! viewport contracts.

pub use crate::input::event::{
    FocusEvent, ImePreedit, Key, KeyLocation, KeyMetadata, KeyboardEvent, Modifiers,
    PointerBoundaryEvent, PointerBoundaryKind, PointerButton, PointerEvent, PointerPhase, UiEvent,
};
pub use crate::input::event_ctx::{EventCtx, EventHandled};
pub use crate::layout::{BoxConstraints, LayoutDiagnostic, LayoutError};
pub use crate::renderer::{FrameTarget, Viewport};
pub use crate::scene::primitive::{
    ExternalDamageFn, ExternalDrawContext, ExternalDrawFn, ExternalDrawGpu, ExternalDrawId,
    ExternalDrawMode, ExternalImeFn, ExternalRoundedClip, ExternalScheduleDemand,
    ExternalScheduleFn, Primitive, ScissorRect,
};
pub use crate::text::{TextMetrics, WrappedLineRow, wrap_lines_to_width};
pub use crate::view::PrimitiveLeaf;
pub use crate::widgets::external_surface::{
    ExternalCursorFn, ExternalInputFn, ExternalSurface, ExternalUnmountFn,
};
pub use wgpu::RenderPass;
