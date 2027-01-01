//! Reloadable application UI presentation and composition boundary.

#[cfg(feature = "hmr")]
#[allow(unused_extern_crates)]
extern crate harbor_dev_dylib;

#[cfg(test)]
#[path = "../../../tests/support/gpu.rs"]
mod test_gpu;

pub(crate) mod appearance;
pub(crate) mod confirmation;
pub(crate) mod copy_mode;
pub(crate) mod disconnect;
pub(crate) mod group_popup;
pub(crate) mod notifications;
pub(crate) mod palette;
pub(crate) mod pane_modal;
pub(crate) mod quick_save;
pub(crate) mod quick_select;
pub(crate) mod resume_overlay;
pub(crate) mod scratchpad;
pub(crate) mod search_bar;
pub(crate) mod tab_popup;
pub(crate) mod tab_rail;
pub mod workspace;

use harbor_app::workspace::MainWindowRootInputs;
use harbor_widget::prelude::Component;

/// Builds a fresh application root for the active dynamic-library generation.
///
/// The Host must drop the returned component and every View it built before this
/// library generation is unloaded.
#[unsafe(no_mangle)]
pub fn build_root(inputs: MainWindowRootInputs) -> Box<dyn Component> {
    Box::new(workspace::main_window_root(inputs))
}
