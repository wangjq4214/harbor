//! Application models and widget composition shared by the Runtime Host and debug UI library.

#[cfg(test)]
#[path = "../../../tests/support/gpu.rs"]
mod test_gpu;

pub mod command;
pub mod overlay;
pub mod pane;
pub mod scratchpad;
pub mod tab_model;
pub mod tab_rail;
pub mod terminal_view;
pub mod workspace;
pub use workspace::ProfileLaunchIntent;
pub use workspace::quick_save::{QuickSaveDraft, QuickSaveSubmission};
