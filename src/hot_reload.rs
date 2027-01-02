//! Application-specific glue for the debug-reloadable UI library.

#[allow(unused_extern_crates)]
extern crate harbor_dev_dylib;

use harbor_app::workspace::MainWindowRootInputs;
use harbor_widget::prelude::Component;
use harbor_widget::winit::{WidgetHmrConfig, WidgetHmrWork};

#[hot_lib_reloader::hot_module(
    dylib = "harbor_app_ui",
    loaded_lib_name_template = "{lib_name}_hot_{pid}_{load_counter}"
)]
mod hot_ui {
    use harbor_app::workspace::MainWindowRootInputs;
    use harbor_widget::prelude::Component;

    hot_functions_from_file!("crates/harbor-app-ui/src/lib.rs");

    #[lib_change_subscription]
    pub fn subscribe() -> hot_lib_reloader::LibReloadObserver {}
}

pub(crate) fn build_root(inputs: MainWindowRootInputs) -> Box<dyn Component> {
    hot_ui::build_root(inputs)
}

/// Binds this application's dynamic-library identity to the widget-owned HMR lifecycle.
pub(crate) fn config<W, F>(wake: W, root_factory: F) -> Result<WidgetHmrConfig, String>
where
    W: Fn(WidgetHmrWork) -> bool + Send + 'static,
    F: Fn() -> Box<dyn Component> + 'static,
{
    let observer = std::panic::catch_unwind(hot_ui::subscribe)
        .map_err(|_| "load initial reloadable UI library".to_owned())?;
    Ok(WidgetHmrConfig::new(observer, wake, root_factory))
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, atomic::AtomicBool},
        time::Instant,
    };

    use harbor_app::{
        command::AppCommand,
        tab_model::{PaneBinding, PaneId, ProgressState, SessionId, TabId, TabSnapshot},
        tab_rail::view::TabCommand,
        terminal_view::TerminalWidgetBridge,
        workspace::{MainWindowRootInputs, WorkspaceUiController},
    };
    use harbor_widget::{
        effects::ExternalInvalidation,
        ext::{ExternalDrawId, Key, KeyboardEvent, Modifiers, UiEvent, Viewport},
        prelude::{BuildCx, Component, View},
        runtime::Runtime,
    };

    use super::build_root;

    struct MountedRoot(Box<dyn Component>);

    impl Component for MountedRoot {
        fn build(&self, cx: &mut BuildCx) -> View {
            self.0.build(cx)
        }
    }

    #[test]
    #[allow(clippy::arc_with_non_send_sync)]
    fn dynamic_generation_accepts_host_contract_and_builds_a_view() {
        let draw_id = ExternalDrawId::new(1);
        let (bridge, _handle) = TerminalWidgetBridge::new_remote(
            draw_id,
            None,
            Arc::new(AtomicBool::new(false)),
            Arc::new(|_| {}),
            Arc::new(|_| {}),
            Arc::new(|| {}),
        );
        let snapshot = TabSnapshot {
            id: TabId(1),
            group_id: None,
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(1),
                session: SessionId(1),
            },
            title: "test-shell".into(),
            custom_title: None,
            color_tag: None,
            pinned: false,
            working_directory: None,
            shell_integration: None,
            command_status: None,
            command_duration_ms: None,
            progress: ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            unread: false,
            draw_id,
            active: true,
            pane_count: 1,
            maximized: false,
            broadcast_input: false,
            focused_pane_exited: false,
        };
        let controller = WorkspaceUiController::new(vec![snapshot], Some(bridge), 1_200.0);

        let published = controller.clone();
        let keybindings =
            harbor_app::command::resolve_keybindings(&harbor_config::RawKeybindings::default())
                .keybindings;
        controller.set_backdrop(false, [0.0; 3]);
        let root = build_root(MainWindowRootInputs::new(controller, keybindings));
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(1_200, 600, 1.0));
        runtime.set_root(MountedRoot(root));
        let _ = runtime.update(Instant::now());

        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
            Key::Character('t'),
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
        )));
        let actions = published.drain_actions();
        assert_eq!(actions.len(), 1);
        assert!(matches!(
            actions[0].command,
            AppCommand::Tab(TabCommand::New)
        ));
        assert!(published.drain_actions().is_empty());

        assert!(published.tabs().update_presentation(500.0));
        let mut effects = runtime.invalidate_external(ExternalInvalidation::new());
        effects.merge(runtime.update(Instant::now()));
        assert!(effects.request_redraw);
    }
}
