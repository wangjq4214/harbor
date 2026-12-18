//! Application models and widget composition shared by the Runtime Host and debug UI library.

#[cfg(test)]
#[path = "../../../tests/support/gpu.rs"]
mod test_gpu;

pub mod command;
pub mod confirmation;
pub mod notifications;
pub mod popups;
pub mod profiles;
pub use workspace::quick_save::{QuickSaveDraft, QuickSaveSubmission};
mod search;
pub use search::SearchCommandOutcome;
pub mod pane_layout;
pub mod tab_drag;
pub mod tab_manager;
pub mod tab_view;
mod terminal_commands;
pub mod terminal_view;
pub mod workspace;
