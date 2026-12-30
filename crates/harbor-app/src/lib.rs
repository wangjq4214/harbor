//! Application models and widget composition shared by the Runtime Host and debug UI library.

#[cfg(test)]
#[path = "../../../tests/support/gpu.rs"]
mod test_gpu;

pub mod command;
pub mod confirmation;
pub mod notifications;
pub mod popups;
pub mod resume_overlay;
pub use workspace::ProfileLaunchIntent;
pub use workspace::quick_save::{QuickSaveDraft, QuickSaveSubmission};
pub mod pane_drag;
pub mod pane_layout;
pub mod rail_hover;
pub mod scratchpad;
pub mod tab_drag;
pub mod tab_manager;
pub mod tab_view;
pub mod terminal_view;
pub mod workspace;
