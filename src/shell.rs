//! Application shell: winit lifecycle, window bootstrap, frame render, and IPC event bridge.

use std::path::PathBuf;
use std::time::Instant;
#[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
use std::{cell::RefCell, rc::Rc};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoopProxy},
    window::{Window, WindowId},
};

use crate::backdrop::{
    BackdropControllerHandle, MainWindowPlatformHooks, MainWindowPlatformState,
    backdrop_style_for_appearance, os_build, select_backend, wasdk_available,
};
use crate::effects::{apply_control_flow, merge_wait};
use crate::event::AppEvent;
use crate::ipc_client::PendingIpcConnection;
use crate::remote_session::RemoteSessionCoordinator;
use crate::telemetry::{FrameState, HIDDEN_STARTUP_RETRY_DELAY};
use crate::window_helpers::{
    install_setting_change_hook, logical_window_width, query_system_appearance,
};
use harbor_app::workspace::{MainWindowRootInputs, ResolvedAppearance};
#[cfg(not(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions)))]
use harbor_app_ui::workspace::main_window_root;
use harbor_ipc::endpoint::PipeEndpoint;
use harbor_widget::effects::ControlFlowEffect;
use harbor_widget::view::{BuildCx, Component, View};
use harbor_widget::winit::{
    HostFrameOutcome, HostInitContext, HostStartupError, WinitWindowHost, WinitWindowHostBuilder,
};

/// Active session resources that exist while the window and renderer are alive.
pub(crate) struct ActiveSession {
    // Business/IPC state drops before the host-owned Runtime/surface/platform/window/GPU stack.
    remote: RemoteSessionCoordinator,
    show_pending: bool,
    startup_retry_deadline: Option<Instant>,
    window_state_path: Option<PathBuf>,
    last_normal_bounds: Option<crate::window_state::WindowRect>,
    restore_maximized: bool,
    pending_state_save_deadline: Option<Instant>,
    state_saved_on_shutdown: bool,
    backdrop_controller: BackdropControllerHandle,
    last_reconciled_appearance: Option<ResolvedAppearance>,
    last_reconciled_ui_fonts: Option<harbor_config::UiFontSettings>,
    #[cfg(windows)]
    taskbar: crate::taskbar::TaskbarProgress,
    #[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
    hmr_root_inputs: Rc<RefCell<Option<MainWindowRootInputs>>>,
    main_host: WinitWindowHost,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct MainFramePolicy {
    presented: bool,
    show_window: bool,
    schedule_hidden_retry: bool,
    fatal: bool,
}

fn main_frame_policy(outcome: &HostFrameOutcome, show_pending: bool) -> MainFramePolicy {
    let presented = outcome.is_presented();
    MainFramePolicy {
        presented,
        show_window: presented && show_pending,
        schedule_hidden_retry: matches!(outcome, HostFrameOutcome::Skipped { .. }) && show_pending,
        fatal: outcome.is_fatal(),
    }
}

/// Winit coordinator managing the application lifecycle and active session state.
pub(crate) struct Shell {
    pending_connection: Option<PendingIpcConnection>,
    endpoint: PipeEndpoint,
    session: Option<ActiveSession>,
    frame: FrameState,
    event_proxy: EventLoopProxy<AppEvent>,
}

/// Errors that can occur while starting the application.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ShellError {
    #[error("failed to create native window host")]
    Host(#[from] HostStartupError),
    #[error("missing pending IPC connection during window startup")]
    MissingConnection,
    #[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
    #[error("failed to load reloadable application UI: {0}")]
    HotReload(String),
}

/// Type-erases static and dynamic application roots behind one Runtime-owned component.
struct ApplicationRoot(Box<dyn Component>);

impl Component for ApplicationRoot {
    fn build(&self, cx: &mut BuildCx) -> View {
        self.0.build(cx)
    }
}

fn build_application_root(inputs: MainWindowRootInputs) -> Result<ApplicationRoot, ShellError> {
    #[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
    {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::hot_reload::build_root(inputs)
        }))
        .map(ApplicationRoot)
        .map_err(|_| ShellError::HotReload("reloadable UI root factory panicked".to_owned()))
    }

    #[cfg(not(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions)))]
    {
        Ok(ApplicationRoot(Box::new(main_window_root(inputs))))
    }
}

impl ApplicationHandler<AppEvent> for Shell {
    /// Called on start or wake from suspend. Bootstraps the window, GPU, and IPC client session.
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if let Err(error) = self.try_resume(event_loop) {
            tracing::error!(error = %format_args!("{error:#}"), "application error");
            crate::diagnostics::report_fatal(
                "startup",
                &format!("{error:#}"),
                &format!("{error:?}"),
            );
            event_loop.exit();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        session.handle_user_event(event_loop, event);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let host_deadline = self.frame.next_steady_state_deadline();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        session.about_to_wait(event_loop, host_deadline);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        session.handle_window_event(event_loop, window_id, event, &mut self.frame);
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(mut session) = self.session.take() {
            session.persist_window_state_once();
            session.clear_taskbar_progress();
            session.remote.detach_and_close();
        }
    }
}

impl ActiveSession {
    fn persist_window_state(&mut self) {
        if self.show_pending {
            return;
        }
        let Some(path) = self.window_state_path.as_deref() else {
            return;
        };
        let Some(state) = crate::window_state::capture_window_state(
            self.main_host.window(),
            self.last_normal_bounds,
        ) else {
            return;
        };
        self.last_normal_bounds = Some(state.bounds);
        if let Err(error) = crate::window_state::save_window_state(path, state) {
            tracing::warn!(
                path = %path.display(),
                error = %format_args!("{error:#}"),
                "failed to persist window state"
            );
        }
    }

    fn persist_window_state_once(&mut self) {
        if self.state_saved_on_shutdown {
            return;
        }
        self.persist_window_state();
        self.state_saved_on_shutdown = true;
    }

    fn shutdown(&mut self, event_loop: &ActiveEventLoop) {
        self.persist_window_state_once();
        self.clear_taskbar_progress();
        self.remote.detach_and_close();
        event_loop.exit();
    }

    fn exit_gpu_fault(
        &mut self,
        event_loop: &ActiveEventLoop,
        fault: harbor_widget::winit::GpuFault,
    ) {
        tracing::error!(%fault, "fatal shared GPU error");
        crate::diagnostics::report_fatal("gpu", &fault.to_string(), &format!("{fault:?}"));
        self.shutdown(event_loop);
    }

    fn arbitrate_timed_work(
        &mut self,
        combined_flow: &mut ControlFlowEffect,
        changed: bool,
        deadline: Option<Instant>,
    ) {
        if changed && let Some(wait) = self.main_host.request_frame().wait {
            *combined_flow = combined_flow.arbitrate(wait);
        }
        if let Some(deadline) = deadline {
            *combined_flow = combined_flow.arbitrate(ControlFlowEffect::WaitUntil(deadline));
        }
    }

    fn stop_for_gpu_fault(&mut self, event_loop: &ActiveEventLoop) -> bool {
        if let Some(fault) = self.main_host.gpu_fault() {
            self.exit_gpu_fault(event_loop, fault);
            return true;
        }
        event_loop.exiting()
    }

    fn sync_taskbar_progress(&mut self) {
        #[cfg(windows)]
        if let Some(hwnd) = crate::chrome::win32_hwnd(self.main_host.window()) {
            let state = self.remote.active_progress_state();
            self.taskbar.sync(
                windows::Win32::Foundation::HWND(hwnd as *mut std::ffi::c_void),
                state,
            );
        }
    }

    fn clear_taskbar_progress(&mut self) {
        #[cfg(windows)]
        if let Some(hwnd) = crate::chrome::win32_hwnd(self.main_host.window()) {
            self.taskbar.clear(windows::Win32::Foundation::HWND(
                hwnd as *mut std::ffi::c_void,
            ));
        }
    }

    fn sync_appearance(&mut self) {
        let resolved = self.remote.workspace_ui.resolved_appearance();
        let effective_backdrop = self
            .backdrop_controller
            .reconcile_appearance(self.main_host.window(), resolved);
        self.main_host.set_surface_compositing(effective_backdrop);
        self.remote.set_backdrop_available(effective_backdrop);
        self.last_reconciled_appearance = Some(resolved);
        #[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
        if let Some(inputs) = self.hmr_root_inputs.borrow_mut().as_mut() {
            inputs.backdrop_available = effective_backdrop;
            inputs.backdrop_fallback = backdrop_style_for_appearance(resolved).fallback;
        }
    }

    fn reconcile_appearance_if_changed(&mut self) -> bool {
        let resolved = self.remote.workspace_ui.resolved_appearance();
        if self.last_reconciled_appearance == Some(resolved) {
            return false;
        }
        self.sync_appearance();
        true
    }

    fn sync_ui_fonts_if_changed(&mut self, notify: bool) -> bool {
        if self.last_reconciled_ui_fonts.as_ref() == Some(self.remote.ui_fonts()) {
            return false;
        }
        let next = self.remote.ui_fonts().clone();
        match self.main_host.reload_ui_fonts(&next) {
            Ok((warnings, _outcome)) => {
                self.last_reconciled_ui_fonts = Some(next);
                if notify && !warnings.is_empty() {
                    self.remote.workspace_ui.publish_configuration_notice(
                        harbor_app::notifications::ConfigurationNoticeSource::Resource,
                        Some(warnings.join("; ")),
                    );
                }
                true
            }
            Err(error) => {
                tracing::warn!(%error, "failed to load configured UI fonts");
                self.last_reconciled_ui_fonts = Some(next);
                if notify {
                    self.remote.workspace_ui.publish_configuration_notice(
                        harbor_app::notifications::ConfigurationNoticeSource::Resource,
                        Some(format!("failed to load UI fonts: {error}")),
                    );
                }
                false
            }
        }
    }

    fn handle_system_appearance_change(
        &mut self,
        wait: &mut Option<ControlFlowEffect>,
        invalidate_external: bool,
    ) {
        if self
            .remote
            .workspace_ui
            .publish_system_appearance(query_system_appearance())
        {
            let _ = self.reconcile_appearance_if_changed();
            if invalidate_external {
                merge_wait(
                    wait,
                    self.main_host
                        .invalidate_external(harbor_widget::effects::ExternalInvalidation::new())
                        .wait,
                );
            }
            merge_wait(wait, self.main_host.request_frame().wait);
        }
    }

    fn handle_user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        if self.stop_for_gpu_fault(event_loop) {
            return;
        }
        let mut wait = None;
        match event {
            AppEvent::GpuWake => {}
            AppEvent::SystemAppearanceChanged => {
                self.handle_system_appearance_change(&mut wait, true);
            }
            AppEvent::DiagnosticsExported(outcome) => {
                let message = match outcome {
                    Ok(path) => format!("Diagnostics exported to {}", path.display()),
                    Err(error) => format!("Export diagnostics failed: {error}"),
                };
                self.remote.workspace_ui.publish_configuration_notice(
                    harbor_app::notifications::ConfigurationNoticeSource::Command,
                    Some(message),
                );
                merge_wait(&mut wait, self.main_host.request_frame().wait);
            }
            AppEvent::ServerMessage(msg) => {
                merge_wait(
                    &mut wait,
                    self.remote
                        .apply_server_message(*msg, &mut self.main_host, event_loop),
                );
                self.sync_taskbar_progress();
                if self.reconcile_appearance_if_changed() {
                    merge_wait(&mut wait, self.main_host.request_frame().wait);
                }
                if self.sync_ui_fonts_if_changed(true) {
                    merge_wait(&mut wait, self.main_host.request_frame().wait);
                }
                if let Some(deadline) = self.remote.sync_pane_allocations(&self.main_host) {
                    merge_wait(&mut wait, Some(ControlFlowEffect::WaitUntil(deadline)));
                }
            }
            AppEvent::ServerDisconnected(reason) => {
                merge_wait(
                    &mut wait,
                    self.remote.handle_disconnect(reason, &mut self.main_host),
                );
            }
            #[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
            AppEvent::WidgetHostWork(work) => {
                merge_wait(&mut wait, self.main_host.handle_hmr_work(work).wait);
                let focus = self.remote.workspace_ui.terminal_focus();
                merge_wait(&mut wait, self.main_host.request_focus(&focus).wait);
                if let Some(deadline) = self.remote.sync_pane_allocations(&self.main_host) {
                    merge_wait(&mut wait, Some(ControlFlowEffect::WaitUntil(deadline)));
                }
            }
        }
        if let Some(wait) = wait {
            apply_control_flow(event_loop, wait);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop, host_deadline: Option<Instant>) {
        if self.stop_for_gpu_fault(event_loop) {
            return;
        }
        let now = Instant::now();
        let idle = self.main_host.about_to_wait(now, host_deadline);
        if let Some(fault) = idle.fatal {
            self.exit_gpu_fault(event_loop, fault);
            return;
        }
        let mut combined_flow = idle.wait.unwrap_or(ControlFlowEffect::Wait);
        if let Some(deadline) = self.remote.sync_pane_allocations(&self.main_host) {
            combined_flow = combined_flow.arbitrate(ControlFlowEffect::WaitUntil(deadline));
        }

        let (search_busy_changed, search_deadline) = self.remote.advance_timers(now);
        self.arbitrate_timed_work(&mut combined_flow, search_busy_changed, search_deadline);

        let (notices_expired, notice_deadline) =
            self.remote.workspace_ui.advance_notifications(now);
        self.arbitrate_timed_work(&mut combined_flow, notices_expired, notice_deadline);

        let (drag_changed, drag_deadline) = self.remote.workspace_ui.advance_tab_drag(now);
        self.arbitrate_timed_work(&mut combined_flow, drag_changed, drag_deadline);

        let (rail_hover_changed, rail_hover_deadline) =
            self.remote.workspace_ui.advance_rail_hover(now);
        self.arbitrate_timed_work(&mut combined_flow, rail_hover_changed, rail_hover_deadline);

        let (scratchpad_idle_changed, scratchpad_idle_deadline) =
            self.remote.workspace_ui.scratchpad().advance_idle(now);
        if scratchpad_idle_changed {
            self.remote.sync_renderer_visibility(&self.main_host);
        }
        self.arbitrate_timed_work(
            &mut combined_flow,
            scratchpad_idle_changed,
            scratchpad_idle_deadline,
        );

        const IDLE_WARP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
        let _ = self.remote.trim_idle_text_resources(now, IDLE_WARP_TIMEOUT);
        if let Some(deadline) = self.remote.idle_text_resource_deadline(IDLE_WARP_TIMEOUT) {
            combined_flow = combined_flow.arbitrate(ControlFlowEffect::WaitUntil(deadline));
        }

        self.remote.flush_pending_file_drop();

        if let Some(deadline) = self.startup_retry_deadline {
            let due = now >= deadline;
            if due {
                self.startup_retry_deadline = None;
            }
            self.arbitrate_timed_work(&mut combined_flow, due, (!due).then_some(deadline));
        }

        if let Some(deadline) = self.pending_state_save_deadline {
            if now >= deadline {
                self.pending_state_save_deadline = None;
                self.persist_window_state();
            } else {
                combined_flow = combined_flow.arbitrate(ControlFlowEffect::WaitUntil(deadline));
            }
        }

        apply_control_flow(event_loop, combined_flow);
    }

    fn handle_window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
        frame: &mut FrameState,
    ) {
        if self.stop_for_gpu_fault(event_loop) || self.main_host.window_id() != window_id {
            return;
        }
        let mut wait = None;

        if matches!(&event, WindowEvent::CloseRequested) {
            tracing::info!("close requested; detaching from harbor-server");
            self.shutdown(event_loop);
            return;
        }

        match &event {
            WindowEvent::HoveredFile(_) => {
                let pos = crate::window_helpers::cursor_logical_position(self.main_host.window());
                if self.remote.handle_hovered_file(pos) {
                    merge_wait(&mut wait, self.main_host.request_frame().wait);
                }
                if let Some(wait) = wait {
                    apply_control_flow(event_loop, wait);
                }
                return;
            }
            WindowEvent::HoveredFileCancelled => {
                if self.remote.handle_hovered_file_cancelled() {
                    merge_wait(&mut wait, self.main_host.request_frame().wait);
                }
                if let Some(wait) = wait {
                    apply_control_flow(event_loop, wait);
                }
                return;
            }
            WindowEvent::DroppedFile(path) => {
                let pos = crate::window_helpers::cursor_logical_position(self.main_host.window());
                if self.remote.handle_dropped_file(pos, path.clone()) {
                    merge_wait(&mut wait, self.main_host.request_frame().wait);
                }
                if let Some(wait) = wait {
                    apply_control_flow(event_loop, wait);
                }
                return;
            }
            WindowEvent::RedrawRequested => {}
            _ => {
                self.remote.flush_pending_file_drop();
            }
        }

        let scale_changed = matches!(&event, WindowEvent::ScaleFactorChanged { .. });
        let theme_changed = matches!(&event, WindowEvent::ThemeChanged(_));
        let focus_changed = match &event {
            WindowEvent::Focused(focused) => Some(*focused),
            _ => None,
        };

        if matches!(
            &event,
            WindowEvent::Resized(_)
                | WindowEvent::ScaleFactorChanged { .. }
                | WindowEvent::ThemeChanged(_)
                | WindowEvent::Moved(_)
        ) && (self.remote.update_presentation(&self.main_host) || scale_changed)
        {
            merge_wait(
                &mut wait,
                self.main_host
                    .invalidate_external(harbor_widget::effects::ExternalInvalidation::new())
                    .wait,
            );
        }

        let outcome = self.main_host.handle_window_event(&event);
        if matches!(&event, WindowEvent::Resized(size) if size.width == 0 || size.height == 0) {
            self.remote.trim_image_cache(0);
            let _ = self
                .remote
                .trim_idle_text_resources(Instant::now(), std::time::Duration::ZERO);
        }
        if !self.show_pending && matches!(&event, WindowEvent::Moved(_) | WindowEvent::Resized(_)) {
            if let Some(rect) =
                crate::window_state::capture_normal_window_rect(self.main_host.window())
            {
                self.last_normal_bounds = Some(rect);
            }
            self.pending_state_save_deadline =
                Some(Instant::now() + crate::window_state::WINDOW_STATE_SAVE_DEBOUNCE);
        }
        if let Some(fault) = outcome.fatal {
            self.exit_gpu_fault(event_loop, fault);
            return;
        }
        if event_loop.exiting() {
            return;
        }
        if let Some(focused) = focus_changed {
            if !focused && self.remote.clear_file_drop_highlight() {
                merge_wait(&mut wait, self.main_host.request_frame().wait);
            }
            self.remote.workspace_ui.set_window_active(focused);
            self.remote.set_window_focused(focused);
            self.sync_appearance();
            merge_wait(&mut wait, self.main_host.request_frame().wait);
        }
        if theme_changed {
            self.handle_system_appearance_change(&mut wait, false);
        }
        if matches!(&event, WindowEvent::Focused(false))
            && (self.remote.workspace_ui.cancel_palette()
                || self.remote.cancel_quick_save_on_focus_loss())
        {
            merge_wait(
                &mut wait,
                self.main_host
                    .request_focus(&self.remote.workspace_ui.terminal_focus())
                    .wait,
            );
        }
        if scale_changed && self.remote.sync_scale_factor(&self.main_host) {
            merge_wait(
                &mut wait,
                self.main_host
                    .invalidate_external(harbor_widget::effects::ExternalInvalidation::new())
                    .wait,
            );
            merge_wait(&mut wait, self.main_host.request_frame().wait);
        }
        merge_wait(&mut wait, outcome.wait);
        if !matches!(
            &event,
            WindowEvent::RedrawRequested
                | WindowEvent::ModifiersChanged(_)
                | WindowEvent::KeyboardInput { .. }
                | WindowEvent::Ime(_)
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::CursorEntered { .. }
                | WindowEvent::CursorLeft { .. }
        ) && let Some(deadline) = self.remote.sync_pane_allocations(&self.main_host)
        {
            merge_wait(&mut wait, Some(ControlFlowEffect::WaitUntil(deadline)));
        }

        let command_outcome = self
            .remote
            .drain_app_commands(&mut self.main_host, event_loop);
        merge_wait(&mut wait, command_outcome.wait);
        if self.reconcile_appearance_if_changed() {
            merge_wait(&mut wait, self.main_host.request_frame().wait);
        }
        if scale_changed {
            merge_wait(&mut wait, self.main_host.request_frame().wait);
        }
        if command_outcome.close_window {
            self.shutdown(event_loop);
            return;
        }

        if let Some(frame_outcome) = outcome.frame {
            tracing::trace!("redraw requested");
            self.handle_frame_outcome(event_loop, frame, &frame_outcome);
        }
        if let Some(wait) = wait {
            apply_control_flow(event_loop, wait);
        }
    }

    fn handle_frame_outcome(
        &mut self,
        event_loop: &ActiveEventLoop,
        frame: &mut FrameState,
        outcome: &HostFrameOutcome,
    ) {
        if let HostFrameOutcome::Fatal {
            error: harbor_widget::winit::FrameError::SharedGpu(fault),
            ..
        } = outcome
        {
            self.exit_gpu_fault(event_loop, fault.clone());
            return;
        }
        let policy = main_frame_policy(outcome, self.show_pending);
        if policy.presented {
            frame.mark_first_present();
            let _ = frame.next_steady_state_deadline();
        }
        if policy.show_window {
            let window = self.main_host.window();
            crate::window_state::show_window_with_state(window, self.restore_maximized);
            self.show_pending = false;
            self.startup_retry_deadline = None;
        }
        if policy.fatal
            && let HostFrameOutcome::Fatal { error, .. } = outcome
        {
            tracing::error!(?error, "fatal main-window frame error");
            let detail = format!("{error:?}");
            crate::diagnostics::report_fatal("gpu", &detail, &detail);
            self.shutdown(event_loop);
        }
        if policy.schedule_hidden_retry {
            self.startup_retry_deadline = Some(Instant::now() + HIDDEN_STARTUP_RETRY_DELAY);
        }
    }
}

fn map_config_gpu_preference(
    preference: harbor_config::GpuPreference,
) -> harbor_widget::winit::GpuPreference {
    match preference {
        harbor_config::GpuPreference::Auto => harbor_widget::winit::GpuPreference::Auto,
        harbor_config::GpuPreference::LowPower => harbor_widget::winit::GpuPreference::LowPower,
        harbor_config::GpuPreference::HighPerformance => {
            harbor_widget::winit::GpuPreference::HighPerformance
        }
    }
}

pub(crate) fn resolve_gpu_preference(
    env_value: Option<&str>,
    config_preference: harbor_config::GpuPreference,
) -> harbor_widget::winit::GpuPreference {
    if let Some(raw) = env_value {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            match trimmed.to_ascii_lowercase().as_str() {
                "auto" => return harbor_widget::winit::GpuPreference::Auto,
                "low-power" => return harbor_widget::winit::GpuPreference::LowPower,
                "high-performance" => return harbor_widget::winit::GpuPreference::HighPerformance,
                _ => {
                    tracing::warn!(
                        value = %trimmed,
                        "ignoring invalid HARBOR_GPU_PREFERENCE; expected auto, low-power, or high-performance"
                    );
                }
            }
        }
    }
    map_config_gpu_preference(config_preference)
}

impl Shell {
    pub(crate) fn new(
        event_proxy: EventLoopProxy<AppEvent>,
        pending_connection: PendingIpcConnection,
        endpoint: PipeEndpoint,
    ) -> Result<Self, ShellError> {
        Ok(Self {
            pending_connection: Some(pending_connection),
            endpoint,
            session: None,
            frame: FrameState::new(),
            event_proxy,
        })
    }

    fn try_resume(&mut self, event_loop: &ActiveEventLoop) -> std::result::Result<(), ShellError> {
        if self.session.is_some() {
            return Ok(());
        }
        let pending = self
            .pending_connection
            .take()
            .ok_or(ShellError::MissingConnection)?;

        tracing::info!("creating thin client window");
        let window_state_path =
            harbor_config::default_window_state_path(self.endpoint.instance_key.as_deref());
        let saved_state = window_state_path
            .as_deref()
            .and_then(crate::window_state::load_window_state);
        let (restored_bounds, restore_maximized) = match saved_state {
            Some(state) => {
                let monitors = crate::window_state::enumerate_monitor_work_areas();
                let clamped =
                    crate::window_state::validate_and_clamp_bounds(state.bounds, &monitors);
                (clamped, state.maximized)
            }
            None => (None, false),
        };
        let backdrop_style = harbor_config::WindowBackdropStyle::default();
        let platform = MainWindowPlatformHooks::new(
            select_backend(os_build(), wasdk_available()),
            backdrop_style,
        )
        .with_initial_bounds(restored_bounds);
        let backdrop_controller = platform.controller();
        let event_proxy = self.event_proxy.clone();
        let hook_proxy = self.event_proxy.clone();
        let endpoint = self.endpoint.clone();

        #[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
        let hmr_root_inputs = Rc::new(RefCell::new(None::<MainWindowRootInputs>));
        #[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
        let hmr = {
            let wake_proxy = event_proxy.clone();
            let factory_inputs = Rc::clone(&hmr_root_inputs);
            crate::hot_reload::config(
                move |work| {
                    wake_proxy
                        .send_event(AppEvent::WidgetHostWork(work))
                        .is_ok()
                },
                move || {
                    let inputs = factory_inputs
                        .borrow()
                        .as_ref()
                        .expect("initial root inputs installed before HMR activation")
                        .clone();
                    crate::hot_reload::build_root(inputs)
                },
            )
            .map_err(ShellError::HotReload)?
        };
        #[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
        let bootstrap_hmr_inputs = Rc::clone(&hmr_root_inputs);

        let gpu_preference = resolve_gpu_preference(
            std::env::var("HARBOR_GPU_PREFERENCE").ok().as_deref(),
            pending.initial_gpu_preference(),
        );

        let builder = WinitWindowHostBuilder::new(
            Window::default_attributes(),
            move |context: HostInitContext<'_>, _platform_state: &MainWindowPlatformState| {
                install_setting_change_hook(context.window(), hook_proxy);
                let surface = context.surface();
                let (remote, keybindings) = RemoteSessionCoordinator::from_initial_connection(
                    pending,
                    endpoint,
                    crate::remote_session::RemoteSurfaceInit {
                        gpu: std::sync::Arc::clone(context.shared_gpu()),
                        format: surface.format,
                        surface_size: surface.physical_size,
                        scale_factor: context.window().scale_factor() as f32,
                        backdrop_available: context.backdrop_available(),
                        logical_width: logical_window_width(context.window()),
                    },
                    event_proxy,
                )?;
                let is_software_renderer =
                    context.shared_gpu().adapter_info().device_type == wgpu::DeviceType::Cpu;
                remote
                    .workspace_ui
                    .set_software_renderer(is_software_renderer);
                remote
                    .workspace_ui
                    .publish_system_appearance(query_system_appearance());
                context.window().set_title(&remote.active_window_title());
                let resolved = remote.workspace_ui.resolved_appearance();
                let effective_backdrop =
                    context.backdrop_available() && !resolved.opaque_surfaces();
                let effective_fallback = backdrop_style_for_appearance(resolved).fallback;

                let root_inputs = MainWindowRootInputs::new(
                    remote.workspace_ui.clone(),
                    effective_backdrop,
                    effective_fallback,
                    keybindings,
                );
                #[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
                {
                    *bootstrap_hmr_inputs.borrow_mut() = Some(root_inputs.clone());
                }
                let root = build_application_root(root_inputs)
                    .map_err(|error| anyhow::anyhow!(error.to_string()))?;
                Ok((root, remote))
            },
        )
        .with_gpu_wake(harbor_widget::winit::GpuWake::new(self.event_proxy.clone()))
        .with_gpu_preference(gpu_preference)
        .with_platform_hooks(platform);
        #[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
        let builder = builder.with_hmr(hmr);

        let (main_host, remote) = pollster::block_on(builder.build_with_output(event_loop))?;
        let mut session = ActiveSession {
            remote,
            show_pending: true,
            startup_retry_deadline: None,
            window_state_path,
            last_normal_bounds: restored_bounds,
            restore_maximized,
            pending_state_save_deadline: None,
            state_saved_on_shutdown: false,
            backdrop_controller,
            last_reconciled_appearance: None,
            last_reconciled_ui_fonts: Some(harbor_config::UiFontSettings::default()),
            #[cfg(windows)]
            taskbar: crate::taskbar::TaskbarProgress::new(),
            #[cfg(all(feature = "widget-hot-reload", target_os = "windows", debug_assertions))]
            hmr_root_inputs,
            main_host,
        };
        session.sync_appearance();
        session.sync_ui_fonts_if_changed(false);
        session.sync_taskbar_progress();

        let mut wait = None;
        let focus = session.remote.workspace_ui.terminal_focus();
        merge_wait(&mut wait, session.main_host.request_focus(&focus).wait);
        session.remote.sync_pane_allocations(&session.main_host);
        let frame_outcome = session.main_host.present_now();
        merge_wait(&mut wait, frame_outcome.wait());
        session.handle_frame_outcome(event_loop, &mut self.frame, &frame_outcome);
        if let Some(wait) = wait {
            apply_control_flow(event_loop, wait);
        }
        self.session = Some(session);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
