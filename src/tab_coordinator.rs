//! Tab orchestration between Host-owned terminal tab models and declarative UI projection.

use anyhow::Context as _;
use std::sync::{Arc, Mutex};

use harbor_pty::PtyEndpoints;
use harbor_pty::ShellCommand;
use harbor_terminal::{
    Terminal, TerminalAppearance, TerminalGpuAccess, TerminalRenderPipeline, TerminalSize,
    TextMetrics, load_system_fonts,
};
use harbor_widget::{
    effects::ControlFlowEffect,
    scene::primitive::ExternalDrawId,
    winit::{SharedGpu, WinitWindowHost},
};
use winit::{event_loop::EventLoopProxy, window::Window};

use crate::effects::merge_wait;
use crate::event::AppEvent;
use harbor_app::{
    tab_manager::{SessionId, TabActionOutcome, TabManager, TerminalTabResources},
    tab_view::{TabCommand, TabFocusPolicy},
    terminal_view::{TerminalWidgetBridge, terminal_size_from_allocation},
    workspace::WorkspaceUiController,
};
fn report_shell_exit_diagnostics(
    workspace_ui: &WorkspaceUiController,
    source: SessionId,
    binding: Option<harbor_app::tab_manager::PaneBinding>,
    shell_label: &str,
    exit_code: Option<u32>,
    close_window: bool,
) {
    let Some(code) = exit_code.filter(|&code| code != 0) else {
        return;
    };
    tracing::warn!(
        session = %source,
        workspace = binding.map(|b| b.workspace.0),
        pane = binding.map(|b| b.pane.0),
        shell = %shell_label,
        exit_code = code,
        "shell process exited with non-zero status"
    );
    if !close_window {
        workspace_ui.publish_configuration_notice(
            harbor_app::notifications::ConfigurationNoticeSource::Operation,
            Some(format!(
                "Shell ({shell_label}) exited with code {code}. See harbor.log or Troubleshooting for details."
            )),
        );
    }
}

/// Shared startup and accepted-generation conversion; never merges prior overrides.
pub(crate) fn configured_shell(settings: &harbor_config::ShellSettings) -> ShellCommand {
    ShellCommand {
        program: settings.program.clone(),
        args: settings.args.clone(),
        environment: settings.environment.clone(),
        directory: settings.directory.clone(),
        ..ShellCommand::default()
    }
}
pub(crate) fn format_window_title(title: &str) -> String {
    format!("{title} — Harbor")
}

/// Application-visible result of draining one FIFO tab action batch.
#[derive(Debug, Default)]
pub(crate) struct TabDrainOutcome {
    pub(crate) wait: Option<ControlFlowEffect>,
    pub(crate) close_window: bool,
    pub(crate) failed: bool,
}

/// One step in the Host's drained FIFO. This is admission policy, not an effect bus:
/// the Shell still executes commands and owns all native focus/window/clipboard effects.
pub(crate) enum AppActionAdmission {
    Execute {
        request: harbor_app::command::AppCommandRequest,
        clear_palette_focus: bool,
        profile: Option<harbor_app::profiles::ProfileLaunchIntent>,
    },
    Rejected {
        request: harbor_app::command::AppCommandRequest,
        reason: &'static str,
        restore_terminal_focus: bool,
    },
}

/// Pull after each execution so a gate raised by Paste applies to the remainder.
/// Palette admission precedes the gate: even a blocked request retires its own editor.
fn next_app_action(
    actions: &mut impl Iterator<Item = harbor_app::command::AppCommandRequest>,
    ui: &WorkspaceUiController,
    tabs: &TabManager,
    input_blocked: bool,
) -> Option<AppActionAdmission> {
    use harbor_app::command::CommandSource;
    for request in actions.by_ref() {
        if !ui.popup_request_is_current(request) {
            continue;
        }
        let confirmation_open = ui.confirmation_is_open();
        let blocked = input_blocked || confirmation_open;
        let palette = matches!(request.source, CommandSource::Palette { .. });
        let profile = ui.palette_profile_intent(request);
        if palette && let Err(reason) = ui.take_palette_request(request, tabs, blocked) {
            return Some(AppActionAdmission::Rejected {
                request,
                reason,
                restore_terminal_focus: !ui.popup_is_open() && !blocked,
            });
        }
        let is_confirmation_command = matches!(request.source, CommandSource::Popup { .. })
            && matches!(
                request.command,
                harbor_app::command::AppCommand::ConfirmConfirmation
                    | harbor_app::command::AppCommand::CancelConfirmation
            );
        if is_confirmation_command {
            return Some(AppActionAdmission::Execute {
                request,
                clear_palette_focus: false,
                profile: None,
            });
        }
        if confirmation_open {
            continue;
        }
        if ui.quick_save_is_open()
            && !matches!(
                request.command,
                harbor_app::command::AppCommand::AdvanceQuickSave
                    | harbor_app::command::AppCommand::EditQuickSave
                    | harbor_app::command::AppCommand::CancelQuickSave
                    | harbor_app::command::AppCommand::CommitQuickSave
            )
        {
            continue;
        }
        if !input_blocked {
            if request.command == harbor_app::command::AppCommand::LaunchProfile
                && profile.is_none()
            {
                return Some(AppActionAdmission::Rejected {
                    request,
                    reason: "Profile selection expired",
                    restore_terminal_focus: !ui.popup_is_open(),
                });
            }
            return Some(AppActionAdmission::Execute {
                request,
                clear_palette_focus: palette,
                profile,
            });
        }
    }
    None
}

/// Window-independent factory policy and the real application-thread transaction.
/// Platform/window ownership stays in TerminalTabFactory; no publication occurs until
/// all model/render preparations and group PTY effects have succeeded.
struct TerminalConfiguration {
    shell_command: ShellCommand,
    profiles: std::collections::BTreeMap<harbor_config::ProfileId, harbor_config::SessionProfile>,
    font_settings: harbor_config::FontSettings,
    history: harbor_config::HistoryLimits,
    // Effective selection warnings survive no-change reloads until the font
    // request changes successfully; silence must not imply the request took effect.
    font_warnings: Vec<String>,
    metrics: TextMetrics,
    appearance: TerminalAppearance,
    // A rejected group may leave a reconciled model at a different PTY size (ADR 0061).
    // Settings equality is not evidence that geometry no longer needs recovery.
    geometry_recovery_pending: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReloadStage {
    Font,
    Metrics,
    Palette,
    Model,
    Gpu,
    Pty(TerminalSize),
}

impl TerminalConfiguration {
    #[allow(clippy::too_many_arguments)]
    fn apply(
        &mut self,
        tabs: &mut TabManager,
        workspace_ui: &WorkspaceUiController,
        gpu: TerminalGpuAccess<'_>,
        settings: &harbor_config::Settings,
        scale: f32,
        surface: (u32, u32),
        mut preflight: impl FnMut(usize, ReloadStage) -> anyhow::Result<()>,
    ) -> anyhow::Result<Vec<String>> {
        let font_changed = settings.font != self.font_settings;
        let history_changed = settings.history != self.history;
        if !font_changed && !history_changed && !self.geometry_recovery_pending {
            return self.apply_color_only(tabs, workspace_ui, settings, scale, &mut preflight);
        }
        self.apply_full_reload(
            tabs,
            workspace_ui,
            gpu,
            settings,
            scale,
            surface,
            font_changed,
            &mut preflight,
        )
    }

    fn apply_color_only(
        &mut self,
        tabs: &mut TabManager,
        workspace_ui: &WorkspaceUiController,
        settings: &harbor_config::Settings,
        scale: f32,
        preflight: &mut impl FnMut(usize, ReloadStage) -> anyhow::Result<()>,
    ) -> anyhow::Result<Vec<String>> {
        if settings.colors != self.appearance.palette() {
            let targets = tabs.configuration_targets();
            anyhow::ensure!(!targets.is_empty(), "no applicable terminal sessions");
            // Acquire every model before publishing a palette. No renderer, allocation,
            // reader barrier or PTY operation is involved in a color-only change.
            let mut terminals = targets
                .iter()
                .map(|(id, terminal, _)| {
                    terminal
                        .lock()
                        .map_err(|_| anyhow::anyhow!("session {id}: terminal lock unavailable"))
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            let mut palettes = Vec::new();
            for (index, terminal) in terminals.iter_mut().enumerate() {
                preflight(index, ReloadStage::Palette).with_context(|| {
                    format!("session {}: palette preparation", targets[index].0)
                })?;
                let size = TerminalSize {
                    rows: terminal.screen().rows(),
                    cols: terminal.screen().cols(),
                };
                // Same-size preparation owns exclusive model access without a resize/barrier.
                palettes.push(terminal.prepare_configuration_with_history(size, settings.history)?);
            }
            for palette in palettes {
                palette.commit(settings.colors, None, scale);
            }
            self.appearance = TerminalAppearance::from_palette(settings.colors);
        }
        self.shell_command = configured_shell(&settings.shell);
        self.profiles = settings.profiles.clone();
        workspace_ui.publish_profiles(self.profiles.clone());
        // Bindings and launch/restart-only changes do not depend on session resources.
        Ok(self.font_warnings.clone())
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_full_reload(
        &mut self,
        tabs: &mut TabManager,
        workspace_ui: &WorkspaceUiController,
        gpu: TerminalGpuAccess<'_>,
        settings: &harbor_config::Settings,
        scale: f32,
        surface: (u32, u32),
        font_changed: bool,
        preflight: &mut impl FnMut(usize, ReloadStage) -> anyhow::Result<()>,
    ) -> anyhow::Result<Vec<String>> {
        let targets = tabs.configuration_targets();
        anyhow::ensure!(!targets.is_empty(), "no applicable terminal sessions");
        let mut warnings = if font_changed {
            Vec::new()
        } else {
            self.font_warnings.clone()
        };
        let mut fonts = Vec::new();
        let mut metrics = self.metrics;
        if font_changed {
            for (index, (id, _, _)) in targets.iter().enumerate() {
                preflight(index, ReloadStage::Font)
                    .with_context(|| format!("session {id}: terminal font acquisition"))?;
                let font = load_system_fonts(&settings.font)
                    .with_context(|| format!("session {id}: terminal font acquisition"))?;
                if let Some(warning) = font.selection_warning()
                    && !warnings.iter().any(|item| item == warning)
                {
                    warnings.push(warning.to_owned());
                }
                preflight(index, ReloadStage::Metrics)
                    .with_context(|| format!("session {id}: primary font metrics"))?;
                let measured = TextMetrics::from_font_metrics(font.font_metrics());
                if index == 0 {
                    metrics = measured;
                }
                anyhow::ensure!(
                    measured == metrics,
                    "session {id}: inconsistent primary font metrics"
                );
                fonts.push(font);
            }
        }
        let visible = tabs.visible_bindings();
        let allocations = workspace_ui.pane_allocations();
        let sizes = targets
            .iter()
            .map(|(id, terminal, bridge)| {
                let visible_binding = visible.iter().find(|binding| binding.session == *id);
                let size = if let Some(binding) = visible_binding.filter(|_| font_changed) {
                    let rect = allocations
                        .iter()
                        .find(|allocation| {
                            allocation.binding == *binding && allocation.draw_id == bridge.draw_id()
                        })
                        .map(|allocation| allocation.rect)
                        .context("visible pane allocation is unavailable for font reload")?;
                    terminal_size_from_allocation(rect, scale, surface, &metrics)
                        .context("pane allocation/metrics are not drawable for font reload")?
                } else {
                    let terminal = terminal
                        .lock()
                        .map_err(|_| anyhow::anyhow!("session {id}: terminal lock unavailable"))?;
                    let current = TerminalSize {
                        rows: terminal.screen().rows(),
                        cols: terminal.screen().cols(),
                    };
                    if self.geometry_recovery_pending {
                        tabs.configuration_size(*id).unwrap_or(current)
                    } else {
                        current
                    }
                };
                Ok((*id, size))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let mut terminals = targets
            .iter()
            .map(|(id, terminal, _)| {
                terminal
                    .lock()
                    .map_err(|_| anyhow::anyhow!("session {id}: terminal lock unavailable"))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let renderers = targets
            .iter()
            .map(|(id, _, bridge)| {
                bridge
                    .renderer()
                    .with_context(|| format!("session {id}: renderer unavailable"))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let mut renderers = renderers
            .iter()
            .enumerate()
            .map(|(index, renderer)| {
                renderer.lock().map_err(|_| {
                    anyhow::anyhow!("session {}: renderer lock unavailable", targets[index].0)
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let mut transactions = terminals
            .iter_mut()
            .enumerate()
            .map(|(index, terminal)| {
                preflight(index, ReloadStage::Model).with_context(|| {
                    format!(
                        "session {}: reader barrier/model preparation",
                        targets[index].0
                    )
                })?;
                terminal
                    .prepare_configuration_with_history(sizes[index].1, settings.history)
                    .with_context(|| {
                        format!(
                            "session {}: reader barrier/model preparation",
                            targets[index].0
                        )
                    })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let mut replacements = Vec::new();
        if font_changed {
            for (index, font) in fonts.into_iter().enumerate() {
                preflight(index, ReloadStage::Gpu).with_context(|| {
                    format!("session {}: GPU font preparation", targets[index].0)
                })?;
                replacements.push(
                    renderers[index]
                        .prepare_fonts(gpu, font, &transactions[index].update(settings.colors))
                        .with_context(|| {
                            format!("session {}: GPU font preparation", targets[index].0)
                        })?,
                );
            }
        }
        // Conservatively retry geometry after any rejected native group. In particular,
        // compensation failure can mutate a model while the accepted settings stay old.
        self.geometry_recovery_pending = true;
        harbor_terminal::resize_configuration_group_with_check(&mut transactions, |index, size| {
            preflight(index, ReloadStage::Pty(size))
        })
        .map_err(|error| {
            anyhow::anyhow!(
                "{}",
                error
                    .failures
                    .into_iter()
                    .map(|(index, message)| format!("session {}: {message}", targets[index].0))
                    .collect::<Vec<_>>()
                    .join("; ")
            )
        })?;
        // From this point all publication consists of infallible ownership/state moves.
        if font_changed {
            for (renderer, replacement) in renderers.iter_mut().zip(replacements) {
                **renderer = replacement;
            }
        }
        for (transaction, renderer) in transactions.into_iter().zip(renderers.iter()) {
            transaction.commit(settings.colors, Some(renderer.viewport()), scale);
        }
        self.font_warnings = warnings.clone();
        self.font_settings = settings.font.clone();
        self.history = settings.history;
        self.metrics = metrics;
        self.appearance = TerminalAppearance::from_palette(settings.colors);
        self.shell_command = configured_shell(&settings.shell);
        self.profiles = settings.profiles.clone();
        workspace_ui.publish_profiles(self.profiles.clone());
        // Effective clipboard delivery remains the startup policy, including for new tabs.
        tabs.accept_configuration_sizes(&sizes);
        self.geometry_recovery_pending = false;
        Ok(warnings)
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_new_terminal(
        &self,
        gpu: TerminalGpuAccess<'_>,
        fonts: harbor_terminal::FontBook,
        size: TerminalSize,
        surface: (u32, u32),
        backdrop_available: bool,
        clipboard_delivery: harbor_terminal::ClipboardDelivery,
    ) -> anyhow::Result<(Terminal, TerminalRenderPipeline)> {
        let mut terminal = Terminal::new_headless_with_history(
            size.rows,
            size.cols,
            self.appearance,
            self.history,
        );
        terminal.set_backdrop_available(backdrop_available);
        terminal.set_clipboard_delivery(clipboard_delivery);
        let renderer = TerminalRenderPipeline::new(
            gpu,
            (surface.0.max(1), surface.1.max(1)),
            fonts,
            self.metrics,
            &terminal.read_update(std::time::Instant::now()),
        )?;
        Ok((terminal, renderer))
    }
}

/// Factory configuration for spawning new Host-owned terminal tabs.
pub(crate) struct TerminalTabFactory {
    gpu: Arc<SharedGpu>,
    format: wgpu::TextureFormat,
    configuration: TerminalConfiguration,
    backdrop_available: bool,
    event_proxy: EventLoopProxy<AppEvent>,
    input_gate: Arc<std::sync::atomic::AtomicBool>,
    clipboard_delivery: harbor_terminal::ClipboardDelivery,
}

impl TerminalTabFactory {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        gpu: Arc<SharedGpu>,
        format: wgpu::TextureFormat,
        shell_command: ShellCommand,
        profiles: std::collections::BTreeMap<
            harbor_config::ProfileId,
            harbor_config::SessionProfile,
        >,
        font_settings: harbor_config::FontSettings,
        history: harbor_config::HistoryLimits,
        font_warnings: Vec<String>,
        metrics: TextMetrics,
        appearance: TerminalAppearance,
        backdrop_available: bool,
        event_proxy: EventLoopProxy<AppEvent>,
        input_gate: Arc<std::sync::atomic::AtomicBool>,
        clipboard_delivery: harbor_terminal::ClipboardDelivery,
    ) -> Self {
        Self {
            gpu,
            format,
            configuration: TerminalConfiguration {
                shell_command,
                profiles,
                font_settings,
                history,
                font_warnings,
                geometry_recovery_pending: false,
                metrics,
                appearance,
            },
            backdrop_available,
            event_proxy,
            input_gate,
            clipboard_delivery,
        }
    }

    pub(crate) fn metrics(&self) -> TextMetrics {
        self.configuration.metrics
    }

    pub(crate) fn default_terminal_size(&self, surface_size: (u32, u32)) -> TerminalSize {
        Terminal::terminal_size_for(surface_size, &self.configuration.metrics)
    }

    pub(crate) fn create_resources(
        &self,
        session_id: SessionId,
        draw_id: ExternalDrawId,
        size: TerminalSize,
        surface_size: (u32, u32),
    ) -> anyhow::Result<TerminalTabResources> {
        self.create_resources_with_command(
            session_id,
            draw_id,
            size,
            surface_size,
            &self.configuration.shell_command,
        )
    }

    /// T0002 factory seam: preserve cleanup proof across every post-spawn error.
    pub(crate) fn create_split_attempt(
        &self,
        session_id: SessionId,
        draw_id: ExternalDrawId,
        size: TerminalSize,
        surface_size: (u32, u32),
        command: &ShellCommand,
        probe: Option<&crate::split_launch::StartupProbe>,
    ) -> crate::split_launch::AttemptLaunch {
        let mut cleanup = None;
        let resources = self.create_resources_observed(
            session_id,
            draw_id,
            size,
            surface_size,
            command,
            probe,
            &mut cleanup,
        );
        crate::split_launch::AttemptLaunch { resources, cleanup }
    }

    fn create_resources_with_command(
        &self,
        session_id: SessionId,
        draw_id: ExternalDrawId,
        size: TerminalSize,
        surface_size: (u32, u32),
        command: &ShellCommand,
    ) -> anyhow::Result<TerminalTabResources> {
        self.create_resources_observed(
            session_id,
            draw_id,
            size,
            surface_size,
            command,
            None,
            &mut None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn create_resources_observed(
        &self,
        session_id: SessionId,
        draw_id: ExternalDrawId,
        size: TerminalSize,
        surface_size: (u32, u32),
        command: &ShellCommand,
        probe: Option<&crate::split_launch::StartupProbe>,
        cleanup: &mut Option<crate::split_launch::Cleanup>,
    ) -> anyhow::Result<TerminalTabResources> {
        let fonts = load_system_fonts(&self.configuration.font_settings)?;
        let mut endpoints = PtyEndpoints::spawn_shell(
            harbor_pty::TerminalSize {
                rows: size.rows,
                cols: size.cols,
            },
            command,
        )?;
        *cleanup = Some(crate::split_launch::Cleanup::Native(
            endpoints.shutdown_receipt(),
        ));
        if let Some(probe) = probe {
            endpoints.observe_output(probe.observer());
        }
        let shell_name = endpoints.shell_name().to_owned();
        let exit_event_proxy = self.event_proxy.clone();
        endpoints.observe_exit(move || {
            // Reuse the source-qualified Host wake. The reducer checks the actual
            // shell handle; an OSC 133 foreground-completion marker is not exit.
            let _ = exit_event_proxy.send_event(AppEvent::TerminalOutputReady(session_id));
        })?;
        let output_event_proxy = self.event_proxy.clone();
        let hyperlink_event_proxy = self.event_proxy.clone();
        let gpu = TerminalGpuAccess::new(self.gpu.device(), self.gpu.queue(), self.format);
        let (terminal, renderer) = self.configuration.prepare_new_terminal(
            gpu,
            fonts,
            size,
            surface_size,
            self.backdrop_available,
            self.clipboard_delivery,
        )?;
        // Only the session takes endpoint ownership and starts the reader.
        let terminal = terminal.start_session_from_endpoints(endpoints, move || {
            output_event_proxy
                .send_event(AppEvent::TerminalOutputReady(session_id))
                .is_ok()
        })?;
        #[allow(clippy::arc_with_non_send_sync)]
        let terminal = Arc::new(Mutex::new(terminal));
        let bridge = TerminalWidgetBridge::new_rendered_with_hyperlink_activation(
            draw_id,
            Arc::clone(&terminal),
            renderer,
            Arc::clone(&self.input_gate),
            Arc::new(move |uri| {
                let _ = hyperlink_event_proxy.send_event(AppEvent::OpenHyperlink(session_id, uri));
            }),
        );
        Ok(TerminalTabResources::new(terminal, bridge, shell_name))
    }
}

/// Owns cancellation, never Terminal mutex guards, across event-loop turns.
pub(crate) struct ConfigurationAcquisition {
    members: Vec<(
        SessionId,
        Arc<Mutex<Terminal>>,
        harbor_terminal::ConfigurationBarrier,
    )>,
}

impl ConfigurationAcquisition {
    fn begin(tabs: &TabManager) -> anyhow::Result<Self> {
        let mut members = Vec::new();
        for (id, terminal, _) in tabs.configuration_targets() {
            let lease = terminal
                .lock()
                .map_err(|_| anyhow::anyhow!("session {id}: terminal lock unavailable"))?
                .begin_configuration_resize()
                .with_context(|| format!("session {id}: reader barrier acquisition"))?;
            members.push((id, terminal, lease));
        }
        Ok(Self { members })
    }

    pub(crate) fn poll(&self, tabs: &TabManager) -> anyhow::Result<bool> {
        let targets = tabs.configuration_targets();
        anyhow::ensure!(
            targets.len() == self.members.len()
                && targets
                    .iter()
                    .zip(&self.members)
                    .all(|((id, terminal, _), (old_id, old, _))| id == old_id
                        && Arc::ptr_eq(terminal, old)),
            "terminal membership changed during configuration acquisition"
        );
        let mut ready = true;
        for (id, _, lease) in &self.members {
            ready &= lease
                .is_ready()
                .with_context(|| format!("session {id}: reader barrier"))?;
        }
        Ok(ready)
    }
}

/// Coordinator managing Host-owned terminal tab models and their declarative UI projection.
pub(crate) struct TabCoordinator {
    tabs: TabManager,
    workspace_ui: WorkspaceUiController,
    factory: TerminalTabFactory,
}

impl TabCoordinator {
    /// One extra bounded admission for the sole unpublished session, never a draw sweep.
    pub(crate) fn advance_split_authentication(
        &self,
        target: harbor_app::tab_manager::PaneBinding,
        scale: f32,
        surface: (u32, u32),
    ) -> bool {
        self.workspace_ui.advance_split_authentication(
            target,
            scale,
            surface,
            &self.factory.metrics(),
        )
    }
    /// Capture only on an explicit production split action, never on metadata.
    pub(crate) fn begin_split(&mut self) -> anyhow::Result<crate::split_launch::SplitOperation> {
        crate::split_launch::SplitOperation::begin(
            &mut self.tabs,
            self.factory.configuration.shell_command.clone(),
        )
    }

    /// Poll from the Host turn/deadline, not draw or metadata callbacks.
    pub(crate) fn poll_split(
        &self,
        operation: &mut crate::split_launch::SplitOperation,
        size: TerminalSize,
        surface: (u32, u32),
        now: std::time::Instant,
    ) -> crate::split_launch::SplitPoll {
        let (target, draw) = operation.target();
        operation.poll(&self.tabs, now, |command, probe| {
            self.factory
                .create_split_attempt(target.session, draw, size, surface, command, probe)
        })
    }

    /// Claim and attach atomically in this Host turn; caller owns UI admission/focus policy.
    pub(crate) fn attach_split(
        &mut self,
        ready: crate::split_launch::SplitReady,
        operation: crate::split_launch::OperationId,
        axis: harbor_widget::SplitAxis,
    ) -> anyhow::Result<(TabActionOutcome, crate::split_launch::LaunchKind)> {
        let prepared = ready.claim(&self.tabs, operation)?;
        tracing::debug!(operation = ?prepared.operation, "attaching ready split operation");
        let outcome = self.tabs.attach_split(
            prepared.source,
            prepared.target,
            prepared.draw,
            prepared.resources,
            axis,
        )?;
        self.tabs
            .seed_split_metadata(prepared.target, prepared.metadata);
        self.workspace_ui.publish_panes(&self.tabs);
        Ok((outcome, prepared.kind))
    }
    pub(crate) fn split_source_size(&self) -> Option<TerminalSize> {
        let terminal = self.tabs.active_terminal()?;
        let terminal = terminal.lock().ok()?;
        Some(TerminalSize {
            rows: terminal.screen().rows(),
            cols: terminal.screen().cols(),
        })
    }
    pub(crate) fn cancel_split_reservation(
        &mut self,
        target: harbor_app::tab_manager::PaneBinding,
    ) {
        self.tabs.cancel_split_reservation(target);
    }
    pub(crate) fn focus_split_result(&mut self, target: harbor_app::tab_manager::PaneBinding) {
        self.tabs.focus_pane(target);
    }
    pub(crate) fn execute_pane_command(
        &mut self,
        host: &mut WinitWindowHost,
        command: harbor_app::command::PaneCommand,
    ) -> TabDrainOutcome {
        let mut outcome = self.tabs.execute_pane_command(command);
        // A mounted surface already performed the focus transition and captured its
        // press. Do not cancel that new gesture or reset its focus visibility.
        let pointer_focus = matches!(command, harbor_app::command::PaneCommand::Focus(_));
        if pointer_focus {
            outcome.active_bridge_changed = false;
        }
        self.apply_tab_outcome(
            host,
            outcome,
            if pointer_focus {
                TabFocusPolicy::PreserveRail
            } else {
                TabFocusPolicy::Terminal
            },
        )
    }

    pub(crate) fn active_binding(&self) -> Option<harbor_app::tab_manager::PaneBinding> {
        self.tabs.active_binding()
    }
    pub(crate) fn capture_quick_save(&self) -> Result<harbor_app::QuickSaveDraft, &'static str> {
        crate::profile_save::capture(&self.tabs)
    }
    pub(crate) fn acquire_configuration(
        &self,
        settings: &harbor_config::Settings,
    ) -> anyhow::Result<Option<ConfigurationAcquisition>> {
        if settings.font != self.factory.configuration.font_settings
            || self.factory.configuration.geometry_recovery_pending
        {
            ConfigurationAcquisition::begin(&self.tabs).map(Some)
        } else {
            Ok(None)
        }
    }

    pub(crate) fn configuration_ready(
        &self,
        acquisition: &ConfigurationAcquisition,
    ) -> anyhow::Result<bool> {
        acquisition.poll(&self.tabs)
    }

    /// Return work to the existing output-event path so OSC events, unread flags,
    /// clipboard authorization and presentation notifications are not bypassed.
    pub(crate) fn pending_resize_sessions(&self) -> Vec<SessionId> {
        self.tabs
            .configuration_targets()
            .into_iter()
            .filter_map(|(id, terminal, _)| {
                terminal
                    .lock()
                    .is_ok_and(|terminal| terminal.resize_pending())
                    .then_some(id)
            })
            .collect()
    }

    /// The sole admission point for ordinary multi-tab resize transactions.
    pub(crate) fn advance_resizes(&mut self) -> harbor_app::tab_manager::ResizeBatchOutcome {
        self.tabs.advance_resizes()
    }

    pub(crate) fn resize_deadline(&self) -> Option<std::time::Instant> {
        self.tabs
            .configuration_targets()
            .into_iter()
            .filter_map(|(_, terminal, _)| {
                terminal
                    .lock()
                    .ok()
                    .and_then(|terminal| terminal.resize_deadline())
            })
            .min()
    }
    pub(crate) fn apply_configuration(
        &mut self,
        settings: &harbor_config::Settings,
        scale: f32,
        surface: (u32, u32),
    ) -> anyhow::Result<Vec<String>> {
        let gpu = TerminalGpuAccess::new(
            self.factory.gpu.device(),
            self.factory.gpu.queue(),
            self.factory.format,
        );
        let result = self.factory.configuration.apply(
            &mut self.tabs,
            &self.workspace_ui,
            gpu,
            settings,
            scale,
            surface,
            |_, _| Ok(()),
        );
        self.workspace_ui
            .publish_pane_input_metrics(scale, surface, self.factory.metrics());
        result
    }
    pub(crate) fn new(
        tabs: TabManager,
        workspace_ui: WorkspaceUiController,
        factory: TerminalTabFactory,
    ) -> Self {
        workspace_ui.publish_profiles(factory.configuration.profiles.clone());
        workspace_ui.publish_panes(&tabs);
        Self {
            tabs,
            workspace_ui,
            factory,
        }
    }

    pub(crate) fn next_app_action(
        &self,
        actions: &mut impl Iterator<Item = harbor_app::command::AppCommandRequest>,
        input_blocked: bool,
    ) -> Option<AppActionAdmission> {
        next_app_action(actions, &self.workspace_ui, &self.tabs, input_blocked)
    }
    pub(crate) fn dispatch_terminal_command(
        &self,
        command: harbor_app::command::AppCommand,
    ) -> Result<harbor_terminal::TerminalEventOutcome, &'static str> {
        self.tabs.dispatch_terminal_command(command)
    }

    pub(crate) fn dispatch_search_command(
        &mut self,
        command: harbor_app::command::AppCommand,
    ) -> harbor_app::SearchCommandOutcome {
        self.tabs
            .execute_search_command(command, &self.workspace_ui)
    }

    pub(crate) fn advance_search(&mut self) -> (bool, bool) {
        let tick = self.tabs.advance_search();
        self.workspace_ui
            .publish_search_status(self.tabs.search_status());
        (tick.pending, tick.changed)
    }

    pub(crate) fn active_terminal(&self) -> Option<Arc<Mutex<Terminal>>> {
        self.tabs.active_terminal()
    }

    pub(crate) fn active_live(&self, source: SessionId) -> bool {
        self.tabs.active_live(source)
    }

    pub(crate) fn sync_ui(&self, window: &Window) {
        self.workspace_ui
            .sync_search_source(self.tabs.active_session_id());
        if let Some(title) = self.tabs.active_title() {
            window.set_title(&format_window_title(title));
        }
        self.sync_tab_ui(window);
    }

    pub(crate) fn sync_tab_ui(&self, window: &Window) {
        self.workspace_ui
            .sync_panes(&self.tabs, logical_window_width(window));
    }

    pub(crate) fn update_presentation(&self, window: &Window) -> bool {
        self.workspace_ui
            .tabs()
            .update_presentation(logical_window_width(window))
    }

    pub(crate) fn close_exited_session(&mut self, source: SessionId) -> TabActionOutcome {
        let binding = self.tabs.binding_for_session(source);
        let shell_label = self
            .tabs
            .session_shell_label(source)
            .unwrap_or("shell")
            .to_owned();
        let exit_code = self.tabs.session_terminal(source).and_then(|terminal| {
            terminal
                .lock()
                .ok()
                .and_then(|terminal| terminal.shell_exit_code())
        });
        let outcome = self.tabs.close_exited_session(source);
        if outcome != TabActionOutcome::default() {
            report_shell_exit_diagnostics(
                &self.workspace_ui,
                source,
                binding,
                &shell_label,
                exit_code,
                outcome.close_window,
            );
        }
        outcome
    }

    pub(crate) fn process_output(
        &mut self,
        session_id: SessionId,
    ) -> harbor_app::tab_manager::TabOutputOutcome {
        self.tabs.process_output(session_id)
    }

    pub(crate) fn apply_pending_allocation(
        &mut self,
        scale_factor: f32,
        physical_size: (u32, u32),
    ) {
        self.workspace_ui.publish_pane_input_metrics(
            scale_factor,
            physical_size,
            self.factory.metrics(),
        );
        self.tabs.observe_pane_allocations(
            &self.workspace_ui.pane_allocations(),
            scale_factor,
            physical_size,
            &self.factory.metrics(),
        );
    }

    pub(crate) fn apply_tab_outcome(
        &mut self,
        host: &mut WinitWindowHost,
        outcome: TabActionOutcome,
        focus: TabFocusPolicy,
    ) -> TabDrainOutcome {
        let mut result = TabDrainOutcome::default();
        if outcome.close_window {
            self.sync_ui(host.window());
            result.close_window = true;
            return result;
        }
        let model_changed =
            outcome.active_bridge_changed || outcome.unread_changed || outcome.request_redraw;
        let focus_requested = focus != TabFocusPolicy::PreserveRail;
        if !model_changed && !focus_requested {
            return result;
        }

        if outcome.active_bridge_changed {
            merge_wait(&mut result.wait, host.cancel_active_input_ownership().wait);
        }
        if model_changed {
            self.sync_ui(host.window());
            merge_wait(
                &mut result.wait,
                host.invalidate_external(harbor_widget::effects::ExternalInvalidation::new())
                    .wait,
            );
        }
        let viewport = host.viewport().clone();
        self.apply_pending_allocation(viewport.scale_factor, viewport.physical_size);
        let focus_handle = match focus {
            TabFocusPolicy::PreserveRail => None,
            TabFocusPolicy::RailTab(id) => self.workspace_ui.tabs().tab_focus(id),
            TabFocusPolicy::Terminal => Some(self.workspace_ui.terminal_focus()),
        };
        if let Some(focus_handle) = focus_handle {
            merge_wait(&mut result.wait, host.request_focus(&focus_handle).wait);
        }
        result
    }

    /// Typed Host operation, intentionally separate from ordinary New tab.
    pub(crate) fn execute_profile_launch(
        &mut self,
        host: &mut WinitWindowHost,
        intent: harbor_app::profiles::ProfileLaunchIntent,
    ) -> TabDrainOutcome {
        let surface = host.viewport().physical_size;
        let size = self
            .tabs
            .last_broadcast_size()
            .unwrap_or_else(|| self.factory.default_terminal_size(surface));
        let result = crate::profile_launch::create_tab(
            &mut self.tabs,
            &self.factory.configuration.profiles,
            &intent,
            |id, draw, command| {
                self.factory
                    .create_resources_with_command(id, draw, size, surface, command)
            },
        );
        match result {
            Ok(outcome) => {
                self.workspace_ui.publish_configuration_notice(
                    harbor_app::notifications::ConfigurationNoticeSource::Operation,
                    None,
                );
                self.apply_tab_outcome(host, outcome, TabFocusPolicy::Terminal)
            }
            Err(error) => {
                self.workspace_ui.report_configuration_result(format!(
                    "New session failed: {error:#}. Existing sessions are unchanged."
                ));
                TabDrainOutcome {
                    wait: host.request_frame().wait,
                    failed: true,
                    close_window: false,
                }
            }
        }
    }

    pub(crate) fn execute_tab_command(
        &mut self,
        host: &mut WinitWindowHost,
        command: TabCommand,
        requested_focus: TabFocusPolicy,
    ) -> TabDrainOutcome {
        let focus = match (requested_focus, command) {
            (TabFocusPolicy::PreserveRail, TabCommand::Close(id)) => self
                .tabs
                .neighbor_for_close(id)
                .map(TabFocusPolicy::RailTab)
                .unwrap_or(TabFocusPolicy::PreserveRail),
            (focus, _) => focus,
        };
        let surface_size = host.viewport().physical_size;
        let size = self
            .tabs
            .last_broadcast_size()
            .unwrap_or_else(|| self.factory.default_terminal_size(surface_size));
        let outcome = match self.tabs.execute_command(command, |session_id, draw_id| {
            self.factory
                .create_resources(session_id, draw_id, size, surface_size)
        }) {
            Ok(outcome) => {
                if command == TabCommand::New {
                    self.workspace_ui.publish_configuration_notice(
                        harbor_app::notifications::ConfigurationNoticeSource::Operation,
                        None,
                    );
                }
                outcome
            }
            Err(error) => {
                let message =
                    format!("New session failed: {error:#}. Existing sessions are unchanged.");
                tracing::warn!(%message, "failed to create terminal tab");
                self.workspace_ui.report_configuration_result(message);
                return TabDrainOutcome {
                    wait: host.request_frame().wait,
                    close_window: false,
                    failed: true,
                };
            }
        };
        self.apply_tab_outcome(host, outcome, focus)
    }
}

pub(crate) fn logical_window_width(window: &Window) -> f64 {
    logical_width_from_physical(window.inner_size().width, window.scale_factor())
}

pub(crate) fn logical_width_from_physical(width: u32, scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        f64::from(width) / scale
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests;
