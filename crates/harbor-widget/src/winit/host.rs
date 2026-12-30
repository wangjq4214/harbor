//! Adapter-owned native window, runtime, surface, and presentation lifecycle.

#[cfg(feature = "hmr")]
use super::WidgetHmrWork;
use super::effects::{
    AppliedImeState, apply_editor_clipboard_request, apply_window_effects_checked_with_ime_state,
    apply_window_effects_with_ime_state,
};
#[cfg(feature = "hmr")]
use super::hmr::{WidgetHmrConfig, WidgetHmrRoot, WidgetHmrState, WidgetHmrWorkKind};
use super::{
    FrameError, FrameOutcome, SharedGpu, WindowPresenter, WindowSurface, WinitAdapter,
    WinitFrameTarget,
};
use crate::IntoChildView;
use crate::effects::{
    ClipboardEffect, ClipboardEffectError, ControlFlowEffect, ExternalInvalidation, RuntimeEffects,
};
use crate::input::event::UiEvent;
use crate::renderer::Viewport;
use crate::scene::primitive::ExternalDrawId;
use crate::text::TextMetrics;
use crate::widgets::FocusHandle;
use anyhow::Context as _;
use std::any::Any;
use std::fmt;
use std::sync::Arc;
use std::time::Instant;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowAttributes, WindowId};

/// Identifies the construction stage that failed before a host became usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostStartupStage {
    ConfigureAttributes,
    CreateWindow,
    PlatformSetup,
    GpuBootstrap,
    SurfaceCreation,
    RootConstruction,
    RuntimeInitialization,
}

/// A startup failure annotated with the resource-construction stage.
#[derive(Debug)]
pub struct HostStartupError {
    stage: HostStartupStage,
    source: anyhow::Error,
}

impl HostStartupError {
    fn new(stage: HostStartupStage, source: impl Into<anyhow::Error>) -> Self {
        Self {
            stage,
            source: source.into(),
        }
    }

    pub const fn stage(&self) -> HostStartupStage {
        self.stage
    }
}

impl fmt::Display for HostStartupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "native window host {:?} failed: {}",
            self.stage, self.source
        )
    }
}

impl std::error::Error for HostStartupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}

/// Read-only surface metadata available while constructing the root component.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowSurfaceInfo {
    pub format: wgpu::TextureFormat,
    pub alpha_mode: wgpu::CompositeAlphaMode,
    pub physical_size: (u32, u32),
}

/// Construction-only access to the new window and its compatible GPU resources.
#[derive(Clone, Copy)]
pub struct HostInitContext<'a> {
    window: &'a Window,
    gpu: &'a SharedGpu,
    shared_gpu: &'a Arc<SharedGpu>,
    surface: WindowSurfaceInfo,
    backdrop_available: bool,
    text_metrics: &'a TextMetrics,
}

impl<'a> HostInitContext<'a> {
    pub const fn window(&self) -> &'a Window {
        self.window
    }

    pub const fn gpu(&self) -> &'a SharedGpu {
        self.gpu
    }

    pub const fn shared_gpu(&self) -> &'a Arc<SharedGpu> {
        self.shared_gpu
    }

    pub const fn surface(&self) -> WindowSurfaceInfo {
        self.surface
    }

    /// Returns the final UI text metrics loaded by the Host-owned Runtime.
    pub const fn text_metrics(&self) -> &'a TextMetrics {
        self.text_metrics
    }

    /// Returns the final backdrop decision after the surface alpha mode is known.
    pub const fn backdrop_available(&self) -> bool {
        self.backdrop_available
    }
}

/// Application-provided native setup around window creation.
///
/// The associated setup value is passed to the root factory, then retained as
/// opaque drop-only state for exactly the host lifetime.
pub trait WindowPlatformHooks {
    type Setup: 'static;

    fn configure_attributes(
        &self,
        attributes: WindowAttributes,
    ) -> anyhow::Result<WindowAttributes> {
        Ok(attributes)
    }

    fn window_created(&self, window: &Window) -> anyhow::Result<Self::Setup>;

    /// Finalizes platform setup after surface metadata exists and before root construction.
    fn surface_ready(
        &self,
        _window: &Window,
        _setup: &mut Self::Setup,
        _surface: WindowSurfaceInfo,
    ) -> anyhow::Result<bool> {
        Ok(false)
    }
}

/// Default platform lifecycle seam with no application-specific setup.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopWindowPlatformHooks;

impl WindowPlatformHooks for NoopWindowPlatformHooks {
    type Setup = ();

    fn window_created(&self, _window: &Window) -> anyhow::Result<Self::Setup> {
        Ok(())
    }
}

/// Selects first-window GPU bootstrap or reuse for a subsequent window.
#[derive(Clone)]
enum HostGpuSource {
    Bootstrap,
    Reuse(Arc<SharedGpu>),
}

/// Configures and constructs one complete [`WinitWindowHost`].
pub struct WinitWindowHostBuilder<P, F> {
    attributes: WindowAttributes,
    gpu_source: HostGpuSource,
    gpu_preference: super::GpuPreference,
    gpu_wake: Option<super::GpuWake>,
    platform: P,
    root_factory: F,
    focus_first: bool,
    #[cfg(feature = "hmr")]
    hmr: Option<WidgetHmrConfig>,
}

impl<F> WinitWindowHostBuilder<NoopWindowPlatformHooks, F> {
    pub fn new(attributes: WindowAttributes, root_factory: F) -> Self {
        Self {
            attributes,
            gpu_source: HostGpuSource::Bootstrap,
            gpu_preference: super::GpuPreference::Auto,
            gpu_wake: None,
            platform: NoopWindowPlatformHooks,
            root_factory,
            focus_first: false,
            #[cfg(feature = "hmr")]
            hmr: None,
        }
    }
}

impl<P, F> WinitWindowHostBuilder<P, F> {
    /// Required for bootstrap. Reused devices retain their original native transport.
    pub fn with_gpu_wake(mut self, wake: super::GpuWake) -> Self {
        self.gpu_wake = Some(wake);
        self
    }

    /// Sets the GPU adapter selection preference used when bootstrapping a new `SharedGpu`.
    pub fn with_gpu_preference(mut self, preference: super::GpuPreference) -> Self {
        self.gpu_preference = preference;
        self
    }

    pub fn reuse_gpu(mut self, gpu: Arc<SharedGpu>) -> Self {
        self.gpu_source = HostGpuSource::Reuse(gpu);
        self
    }

    pub fn bootstrap_gpu(mut self) -> Self {
        self.gpu_source = HostGpuSource::Bootstrap;
        self
    }

    pub fn focus_first(mut self, focus_first: bool) -> Self {
        self.focus_first = focus_first;
        self
    }

    pub fn with_platform_hooks<Q>(self, platform: Q) -> WinitWindowHostBuilder<Q, F> {
        WinitWindowHostBuilder {
            attributes: self.attributes,
            gpu_source: self.gpu_source,
            gpu_preference: self.gpu_preference,
            gpu_wake: self.gpu_wake,
            platform,
            root_factory: self.root_factory,
            #[cfg(feature = "hmr")]
            hmr: self.hmr,
            focus_first: self.focus_first,
        }
    }
    #[cfg(feature = "hmr")]
    pub fn with_hmr(mut self, hmr: WidgetHmrConfig) -> Self {
        self.hmr = Some(hmr);
        self
    }
}

impl<P, F> WinitWindowHostBuilder<P, F>
where
    P: WindowPlatformHooks,
{
    /// Builds a host from a one-shot, fallible Component or View factory.
    /// Components are built by the Runtime after setup; existing Views pass through unchanged.
    pub async fn build<R>(
        self,
        event_loop: &ActiveEventLoop,
    ) -> Result<WinitWindowHost, HostStartupError>
    where
        F: for<'a> FnOnce(HostInitContext<'a>, &'a P::Setup) -> anyhow::Result<R>,
        R: IntoChildView + 'static,
    {
        let WinitWindowHostBuilder {
            attributes,
            gpu_source,
            gpu_preference,
            gpu_wake,
            platform,
            root_factory,
            focus_first,
            #[cfg(feature = "hmr")]
            hmr,
        } = self;
        let (host, ()) = WinitWindowHostBuilder {
            attributes,
            gpu_source,
            gpu_preference,
            gpu_wake,
            platform,
            root_factory: move |context: HostInitContext<'_>, setup: &P::Setup| {
                root_factory(context, setup).map(|root| (root, ()))
            },
            #[cfg(feature = "hmr")]
            hmr,
            focus_first,
        }
        .build_with_output(event_loop)
        .await?;
        Ok(host)
    }

    /// Builds a complete host and atomically returns application-owned bootstrap output.
    /// Accepts the same Component/View roots and Runtime-owned mounting protocol as [`Self::build`].
    pub async fn build_with_output<R, A>(
        self,
        event_loop: &ActiveEventLoop,
    ) -> Result<(WinitWindowHost, A), HostStartupError>
    where
        F: for<'a> FnOnce(HostInitContext<'a>, &'a P::Setup) -> anyhow::Result<(R, A)>,
        R: IntoChildView + 'static,
    {
        let attributes = self
            .platform
            .configure_attributes(self.attributes)
            .map_err(|error| HostStartupError::new(HostStartupStage::ConfigureAttributes, error))?;
        let window = Arc::new(event_loop.create_window(attributes).map_err(|error| {
            HostStartupError::new(HostStartupStage::CreateWindow, anyhow::Error::new(error))
        })?);
        let mut platform_state = self
            .platform
            .window_created(&window)
            .map_err(|error| HostStartupError::new(HostStartupStage::PlatformSetup, error))?;

        let (gpu, surface) = match self.gpu_source {
            HostGpuSource::Bootstrap => {
                let (gpu, surface) = SharedGpu::new(
                    Arc::clone(&window),
                    self.gpu_wake.ok_or_else(|| {
                        HostStartupError::new(
                            HostStartupStage::GpuBootstrap,
                            anyhow::anyhow!("GPU bootstrap requires with_gpu_wake"),
                        )
                    })?,
                    self.gpu_preference,
                )
                .await
                .map_err(|error| HostStartupError::new(HostStartupStage::GpuBootstrap, error))?;
                (Arc::new(gpu), surface)
            }
            HostGpuSource::Reuse(gpu) => {
                let surface = gpu
                    .create_window_surface(Arc::clone(&window))
                    .map_err(|error| {
                        HostStartupError::new(HostStartupStage::SurfaceCreation, error)
                    })?;
                (gpu, surface)
            }
        };

        let surface_info = WindowSurfaceInfo {
            format: surface.format(),
            alpha_mode: surface.alpha_mode(),
            physical_size: window.inner_size().into(),
        };
        let backdrop_available = self
            .platform
            .surface_ready(&window, &mut platform_state, surface_info)
            .map_err(|error| HostStartupError::new(HostStartupStage::PlatformSetup, error))?;
        let mut runtime = crate::runtime::Runtime::new();
        runtime.init_renderer(gpu.device(), surface.format());
        if gpu.adapter_info().device_type != wgpu::DeviceType::Cpu {
            runtime.prewarm_backdrop_renderer(gpu.device(), surface.format());
        }
        runtime
            .init_text_renderer(gpu.device(), gpu.queue(), surface.format())
            .context("initialize host text renderer")
            .map_err(|error| {
                HostStartupError::new(HostStartupStage::RuntimeInitialization, error)
            })?;
        let adapter = WinitAdapter::from_window(&window);
        let mut presenter = WindowPresenter::from_window(&window);
        let size = window.inner_size();
        let drawable = size.width != 0 && size.height != 0;
        if drawable {
            // `WindowSurface::from_surface` already configured the swapchain at `size`.
            presenter.mark_surface_configured();
        }
        presenter.set_drawable(drawable);
        runtime.set_viewport(presenter.viewport().clone());

        let root_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (self.root_factory)(
                HostInitContext {
                    window: &window,
                    gpu: gpu.as_ref(),
                    shared_gpu: &gpu,
                    surface: surface_info,
                    backdrop_available,
                    text_metrics: runtime.text_metrics(),
                },
                &platform_state,
            )
        }))
        .map_err(|panic| {
            HostStartupError::new(
                HostStartupStage::RootConstruction,
                anyhow::anyhow!("root factory panicked: {}", panic_message(panic)),
            )
        })?;
        let (root, application_output) = root_result
            .map_err(|error| HostStartupError::new(HostStartupStage::RootConstruction, error))?;

        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| runtime.set_root(root))).map_err(
            |panic| {
                HostStartupError::new(
                    HostStartupStage::RootConstruction,
                    anyhow::anyhow!("root component panicked: {}", panic_message(panic)),
                )
            },
        )?;

        let mut initial_effects = runtime.update(Instant::now());
        if self.focus_first {
            runtime.focus_first_focusable();
            initial_effects.merge(runtime.take_pending_effects());
        }
        let mut initial_effects = presenter.fold_effects(initial_effects);
        initial_effects.merge(presenter.request_frame());
        let mut ime_state = AppliedImeState::default();
        apply_window_effects_with_ime_state(&window, initial_effects, &mut ime_state);

        #[cfg(feature = "hmr")]
        let hmr = self
            .hmr
            .map(WidgetHmrConfig::start)
            .transpose()
            .map_err(|error| {
                HostStartupError::new(
                    HostStartupStage::RuntimeInitialization,
                    anyhow::Error::new(error).context("start widget hot-reload observer"),
                )
            })?
            .flatten();
        if let Some(fault) = gpu.fault() {
            return Err(HostStartupError::new(
                HostStartupStage::RuntimeInitialization,
                fault,
            ));
        }
        Ok((
            WinitWindowHost {
                runtime,
                surface,
                adapter,
                presenter,
                _platform_keepalive: Box::new(platform_state),
                window,
                gpu,
                backdrop_available,
                ime_state,
                #[cfg(feature = "hmr")]
                hmr,
            },
            application_output,
        ))
    }
}

/// The result of a host-owned frame attempt. Presented means submitted/requested,
/// not GPU completion; later asynchronous faults arrive through the wake/idle boundary.
#[derive(Clone, Debug, PartialEq)]
pub enum HostFrameOutcome {
    Presented {
        wait: Option<ControlFlowEffect>,
    },
    PresentedSuboptimal {
        wait: Option<ControlFlowEffect>,
    },
    Skipped {
        wait: Option<ControlFlowEffect>,
    },
    RecoveryScheduled {
        wait: Option<ControlFlowEffect>,
    },
    Fatal {
        error: FrameError,
        wait: Option<ControlFlowEffect>,
    },
}

impl HostFrameOutcome {
    pub const fn wait(&self) -> Option<ControlFlowEffect> {
        match self {
            Self::Presented { wait }
            | Self::PresentedSuboptimal { wait }
            | Self::Skipped { wait }
            | Self::RecoveryScheduled { wait }
            | Self::Fatal { wait, .. } => *wait,
        }
    }

    pub const fn is_presented(&self) -> bool {
        matches!(
            self,
            Self::Presented { .. } | Self::PresentedSuboptimal { .. }
        )
    }

    pub const fn is_fatal(&self) -> bool {
        matches!(self, Self::Fatal { .. })
    }
}

/// A routed native event, including business input drained at the host boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct HostEventOutcome {
    pub fatal: Option<super::GpuFault>,
    pub handled: bool,
    pub external_input: Vec<(ExternalDrawId, UiEvent)>,
    pub frame: Option<HostFrameOutcome>,
    pub wait: Option<ControlFlowEffect>,
}

/// A non-frame host turn and its cross-window wait demand.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostIdleOutcome {
    pub fatal: Option<super::GpuFault>,
    pub wait: Option<ControlFlowEffect>,
}

/// Owns all native and widget state whose invariants are scoped to one window.
///
/// Field order is intentional: runtime/surface state drops before platform
/// keepalive, then the native window, and finally the shared GPU reference.
pub struct WinitWindowHost {
    runtime: crate::runtime::Runtime,
    surface: WindowSurface,
    presenter: WindowPresenter,
    adapter: WinitAdapter,
    _platform_keepalive: Box<dyn Any>,
    window: Arc<Window>,
    gpu: Arc<SharedGpu>,
    backdrop_available: bool,
    ime_state: AppliedImeState,
    #[cfg(feature = "hmr")]
    hmr: Option<WidgetHmrState>,
}

impl WinitWindowHost {
    /// Explicit non-frame observation, also used on GpuWakeEvent delivery.
    pub fn gpu_fault(&self) -> Option<super::GpuFault> {
        self.gpu.fault()
    }

    pub fn window(&self) -> &Window {
        &self.window
    }

    pub fn window_id(&self) -> WindowId {
        self.window.id()
    }

    pub fn gpu(&self) -> &SharedGpu {
        &self.gpu
    }

    pub fn shared_gpu(&self) -> &Arc<SharedGpu> {
        &self.gpu
    }

    pub fn viewport(&self) -> &Viewport {
        self.presenter.viewport()
    }

    pub fn modifiers(&self) -> ModifiersState {
        self.adapter.modifiers()
    }

    pub const fn backdrop_available(&self) -> bool {
        self.backdrop_available
    }

    /// Reconfigures the swapchain alpha mode to match active backdrop translucency.
    /// When `compositing` is false, selects `Opaque` (if supported) to enable MPO scanout.
    pub fn set_surface_compositing(&mut self, compositing: bool) -> wgpu::CompositeAlphaMode {
        self.surface.set_compositing(&self.gpu, compositing)
    }

    /// Records a pointer activation rejected by an application-owned modal gate.
    pub fn quarantine_blocked_pointer_event(&mut self, event: &WindowEvent) {
        self.adapter.quarantine_blocked_pointer_event(event);
    }

    /// Cancels all input ownership before replacing or gating an input subtree.
    pub fn cancel_active_input_ownership(&mut self) -> HostIdleOutcome {
        self.adapter.quarantine_active_pointers();
        let effects = self
            .runtime
            .cancel_active_input_ownership(crate::layout::Point::ZERO);
        self.finish_runtime_turn(effects)
    }

    /// Requests focus for one stable application-owned focus target.
    pub fn request_focus(&mut self, handle: &FocusHandle) -> HostIdleOutcome {
        let effects = self.runtime.request_focus(handle);
        self.finish_runtime_turn(effects)
    }

    /// Removes focus without exposing the underlying runtime.
    pub fn clear_focus(&mut self) -> HostIdleOutcome {
        self.runtime.clear_focus();
        self.finish_runtime_turn(RuntimeEffects::default())
    }

    /// Applies a command-generated clipboard write through the native effect boundary.
    pub fn write_clipboard(&mut self, text: impl Into<String>) -> HostIdleOutcome {
        self.apply_runtime_effects(RuntimeEffects {
            clipboard: Some(ClipboardEffect::write(text)),
            ..RuntimeEffects::default()
        })
    }

    /// Applies an approved clipboard write and preserves the actual native effect outcome.
    /// Empty text clears through the same effect as non-empty text. Errors never contain payloads.
    pub fn write_clipboard_checked(
        &mut self,
        text: impl Into<String>,
    ) -> Result<HostIdleOutcome, ClipboardEffectError> {
        let effects = self.presenter.fold_effects(RuntimeEffects {
            clipboard: Some(ClipboardEffect::write(text)),
            ..RuntimeEffects::default()
        });
        let (wait, clipboard_result) =
            apply_window_effects_checked_with_ime_state(&self.window, effects, &mut self.ime_state);
        clipboard_result
            .expect("clipboard write effect must survive presenter folding")
            .map(|()| self.idle_outcome(wait))
    }

    /// Applies one opaque adapter-owned hot-reload work item on the UI thread.
    #[cfg(feature = "hmr")]
    pub fn handle_hmr_work(&mut self, work: WidgetHmrWork) -> HostIdleOutcome {
        if self.hmr.is_none() {
            return self.idle_outcome(None);
        }

        match work.into_kind() {
            WidgetHmrWorkKind::Prepare {
                generation,
                barrier,
            } => {
                let accepted = self
                    .hmr
                    .as_mut()
                    .is_some_and(|hmr| hmr.lifecycle.begin_prepare(generation));
                if !accepted {
                    tracing::warn!(generation, "ignored stale widget HMR prepare work");
                    drop(barrier);
                    return self.idle_outcome(None);
                }

                self.adapter.quarantine_active_pointers();
                let mut effects = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.runtime
                        .cancel_pointer_captures(crate::layout::Point::ZERO)
                }))
                .unwrap_or_else(|panic| {
                    tracing::error!(
                        generation,
                        error = %panic_message(panic),
                        "widget input cancellation panicked during HMR prepare"
                    );
                    RuntimeEffects::default()
                });
                self.runtime.clear_root();
                effects.merge(self.runtime.update(Instant::now()));
                let outcome = self.finish_runtime_turn(effects);
                // The old library may unload only after every Runtime-owned reference is gone.
                drop(barrier);
                tracing::info!(generation, "prepared widget host for hot reload");
                outcome
            }
            WidgetHmrWorkKind::Activate { generation } => {
                let accepted = self
                    .hmr
                    .as_mut()
                    .is_some_and(|hmr| hmr.lifecycle.begin_activate(generation));
                if !accepted {
                    tracing::warn!(
                        generation,
                        "ignored stale or duplicate widget HMR activation"
                    );
                    return self.idle_outcome(None);
                }

                let installed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let root = {
                        let hmr = self.hmr.as_ref().expect("HMR state checked above");
                        (hmr.root_factory)()
                    };
                    self.runtime.set_root(WidgetHmrRoot(root));
                    let mut effects = self.runtime.update(Instant::now());
                    effects.merge(self.runtime.take_pending_effects());
                    effects
                }));
                let mut effects = match installed {
                    Ok(effects) => effects,
                    Err(panic) => {
                        tracing::error!(
                            generation,
                            error = %panic_message(panic),
                            "widget HMR root activation failed"
                        );
                        self.runtime.clear_root();
                        let effects = self.runtime.update(Instant::now());
                        return self.finish_runtime_turn(effects);
                    }
                };
                effects = self.presenter.fold_effects(effects);
                effects.merge(self.presenter.request_frame());
                self.hmr
                    .as_mut()
                    .expect("HMR state checked above")
                    .lifecycle
                    .finish_activate(generation);
                tracing::info!(generation, "activated widget HMR generation");
                let wait = self.apply_folded_effects(effects);
                self.idle_outcome(wait)
            }
        }
    }

    pub fn invalidate_external(&mut self, work: ExternalInvalidation) -> HostIdleOutcome {
        let mut effects = self.presenter.invalidate_external(&mut self.runtime, work);
        let update = self
            .presenter
            .fold_effects(self.runtime.update(Instant::now()));
        effects.merge(update);
        let wait = self.apply_folded_effects(effects);
        self.idle_outcome(wait)
    }

    /// Schedules a redraw for external-surface content updates (e.g. terminal
    /// output) without invalidating or rebuilding the widget tree.
    pub fn notify_external_surface(&mut self) -> HostIdleOutcome {
        let effects = self
            .presenter
            .notify_external_surface(&mut self.runtime, Instant::now());
        let wait = self.apply_folded_effects(effects);
        self.idle_outcome(wait)
    }

    pub fn request_frame(&mut self) -> HostIdleOutcome {
        let effects = self.presenter.request_frame();
        let wait = self.apply_folded_effects(effects);
        self.idle_outcome(wait)
    }

    /// Loads configured UI fonts, replaces the host Runtime's shared UI `FontBook`,
    /// updates `TextMetrics`, invalidates cached runs, and schedules a redraw.
    /// Returns any non-fatal font selection/fallback warnings.
    pub fn reload_ui_fonts(
        &mut self,
        settings: &harbor_text::UiFontSettings,
    ) -> anyhow::Result<(Vec<String>, HostIdleOutcome)> {
        let fonts = harbor_text::load_ui_fonts(settings)?;
        let warnings = fonts.selection_warnings().to_vec();
        self.runtime.reload_ui_fonts(fonts);
        Ok((warnings, self.request_frame()))
    }

    /// Immediately attempts one frame while retaining presentation policy in the caller.
    pub fn present_now(&mut self) -> HostFrameOutcome {
        self.redraw()
    }

    /// Computes this window's wait demand, including application work that does
    /// not require rendering. A future `host_deadline` survives zero-size
    /// suspension; it does not request a frame or replace Runtime deadlines.
    /// The caller handles due work and refreshes/removes its deadline. Expired
    /// Host deadlines are ignored. Arbitrate the result with other windows and
    /// independent application timers before setting event-loop control flow.
    pub fn about_to_wait(
        &mut self,
        now: Instant,
        host_deadline: Option<Instant>,
    ) -> HostIdleOutcome {
        if let Some(fault) = self.gpu_fault() {
            return HostIdleOutcome {
                fatal: Some(fault),
                wait: None,
            };
        }
        let luma_effects = self.runtime.poll_luminance_readings(self.gpu.device());
        let mut effects = self
            .presenter
            .about_to_wait(&mut self.runtime, now, host_deadline);
        effects.merge(self.presenter.fold_effects(luma_effects));
        let wait = self.apply_folded_effects(effects);
        self.idle_outcome(wait)
    }

    pub fn handle_window_event(&mut self, event: &WindowEvent) -> HostEventOutcome {
        if let Some(fault) = self.gpu_fault() {
            return HostEventOutcome {
                fatal: Some(fault),
                handled: true,
                external_input: Vec::new(),
                frame: None,
                wait: None,
            };
        }
        if matches!(event, WindowEvent::RedrawRequested) {
            let frame = self.redraw();
            return HostEventOutcome {
                fatal: self.gpu_fault(),
                handled: true,
                external_input: self.runtime.drain_external_input(),
                wait: frame.wait(),
                frame: Some(frame),
            };
        }

        #[cfg(feature = "hmr")]
        if self
            .hmr
            .as_ref()
            .is_some_and(|hmr| !hmr.lifecycle.accepts_widget_input())
            && !matches!(
                event,
                WindowEvent::Resized(_)
                    | WindowEvent::ScaleFactorChanged { .. }
                    | WindowEvent::CloseRequested
                    | WindowEvent::Focused(_)
                    | WindowEvent::CursorLeft { .. }
            )
        {
            self.adapter.observe_blocked_widget_event(event);
            return HostEventOutcome {
                fatal: self.gpu_fault(),
                handled: true,
                external_input: Vec::new(),
                frame: None,
                wait: None,
            };
        }

        let physical_size = matches!(event, WindowEvent::ScaleFactorChanged { .. }).then(|| {
            let size = self.window.inner_size();
            (size.width, size.height)
        });
        let outcome = self.presenter.handle_event_with_size(
            &mut self.adapter,
            &mut self.runtime,
            event,
            physical_size,
        );
        if matches!(event, WindowEvent::Resized(size) if size.width == 0 || size.height == 0) {
            let _ = self.gpu.device().poll(wgpu::PollType::Poll);
        }
        if matches!(
            event,
            WindowEvent::Ime(winit::event::Ime::Enabled)
                | WindowEvent::ScaleFactorChanged { .. }
                | WindowEvent::Focused(true)
        ) {
            self.ime_state.invalidate_area();
        }
        let wait = self.apply_folded_effects(outcome.effects);
        HostEventOutcome {
            fatal: self.gpu_fault(),
            handled: outcome.handled,
            external_input: self.runtime.drain_external_input(),
            frame: None,
            wait,
        }
    }

    fn resolve_editor_clipboard(&mut self, effects: &mut RuntimeEffects) {
        if matches!(effects.clipboard, Some(ClipboardEffect::Editor(_)))
            && let Some(ClipboardEffect::Editor(request)) = effects.clipboard.take()
        {
            let id = request.id;
            let result = apply_editor_clipboard_request(request);
            let mut follow_up = self.runtime.complete_clipboard(id, result);
            follow_up.merge(self.runtime.update(Instant::now()));
            follow_up.merge(self.runtime.take_pending_effects());
            effects.merge(self.presenter.fold_effects(follow_up));
        }
    }

    fn apply_folded_effects(&mut self, mut effects: RuntimeEffects) -> Option<ControlFlowEffect> {
        self.resolve_editor_clipboard(&mut effects);
        apply_window_effects_with_ime_state(&self.window, effects, &mut self.ime_state)
    }

    fn idle_outcome(&self, wait: Option<ControlFlowEffect>) -> HostIdleOutcome {
        HostIdleOutcome {
            fatal: self.gpu_fault(),
            wait,
        }
    }

    fn apply_runtime_effects(&mut self, effects: RuntimeEffects) -> HostIdleOutcome {
        let effects = self.presenter.fold_effects(effects);
        let wait = self.apply_folded_effects(effects);
        self.idle_outcome(wait)
    }

    fn finish_runtime_turn(&mut self, mut effects: RuntimeEffects) -> HostIdleOutcome {
        effects.merge(self.runtime.take_pending_effects());
        self.apply_runtime_effects(effects)
    }

    fn redraw(&mut self) -> HostFrameOutcome {
        if let Some(fault) = self.gpu_fault() {
            return HostFrameOutcome::Fatal {
                error: FrameError::SharedGpu(fault),
                wait: None,
            };
        }
        let target = WinitFrameTarget::new(&self.window, &self.gpu, &mut self.surface);
        let frame = self
            .presenter
            .render_with_prepare(&mut self.runtime, target, |runtime| {
                runtime.prepare_text(self.gpu.queue());
            });
        let outcome = finish_frame_with(frame, |effects| self.apply_folded_effects(effects));
        if let Some(fault) = self.gpu_fault() {
            HostFrameOutcome::Fatal {
                error: FrameError::SharedGpu(fault),
                wait: outcome.wait(),
            }
        } else {
            outcome
        }
    }
}

fn panic_message(panic: Box<dyn Any + Send>) -> String {
    if let Some(message) = panic.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = panic.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown panic payload".to_owned()
    }
}

fn finish_frame_with(
    frame: FrameOutcome,
    mut apply_effects: impl FnMut(RuntimeEffects) -> Option<ControlFlowEffect>,
) -> HostFrameOutcome {
    match frame {
        FrameOutcome::Presented(effects) => HostFrameOutcome::Presented {
            wait: apply_effects(effects),
        },
        FrameOutcome::PresentedSuboptimal(effects) => HostFrameOutcome::PresentedSuboptimal {
            wait: apply_effects(effects),
        },
        FrameOutcome::Skipped(effects) => HostFrameOutcome::Skipped {
            wait: apply_effects(effects),
        },
        FrameOutcome::RecoveryRequired(effects) => HostFrameOutcome::RecoveryScheduled {
            wait: apply_effects(effects),
        },
        FrameOutcome::Fatal(error, effects) => HostFrameOutcome::Fatal {
            error,
            wait: apply_effects(effects),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_outcomes_keep_wait_visible_without_runtime_effects() {
        let deadline = Instant::now();
        let outcome = HostFrameOutcome::RecoveryScheduled {
            wait: Some(ControlFlowEffect::WaitUntil(deadline)),
        };
        assert_eq!(outcome.wait(), Some(ControlFlowEffect::WaitUntil(deadline)));
        assert!(!outcome.is_presented());
        assert!(!outcome.is_fatal());
    }

    #[test]
    fn frame_mapping_consumes_effects_once_for_every_disposition() {
        let cases = [
            FrameOutcome::presented(RuntimeEffects::request_redraw()),
            FrameOutcome::presented_suboptimal(RuntimeEffects::request_redraw()),
            FrameOutcome::skipped(RuntimeEffects::request_redraw()),
            FrameOutcome::recovery_required(RuntimeEffects::request_redraw()),
            FrameOutcome::fatal(
                FrameError::out_of_memory(),
                RuntimeEffects::request_redraw(),
            ),
        ];

        for frame in cases {
            let mut applied = 0;
            let outcome = finish_frame_with(frame, |effects| {
                applied += 1;
                assert!(effects.request_redraw);
                Some(ControlFlowEffect::Poll)
            });
            assert_eq!(applied, 1);
            assert_eq!(outcome.wait(), Some(ControlFlowEffect::Poll));
        }
    }

    #[test]
    fn startup_errors_preserve_stage_and_source_context() {
        for stage in [
            HostStartupStage::ConfigureAttributes,
            HostStartupStage::CreateWindow,
            HostStartupStage::PlatformSetup,
            HostStartupStage::GpuBootstrap,
            HostStartupStage::SurfaceCreation,
            HostStartupStage::RootConstruction,
            HostStartupStage::RuntimeInitialization,
        ] {
            let error = HostStartupError::new(stage, anyhow::anyhow!("sentinel failure"));
            assert_eq!(error.stage(), stage);
            assert!(error.to_string().contains("sentinel failure"));
            assert!(std::error::Error::source(&error).is_some());
        }
    }
}
