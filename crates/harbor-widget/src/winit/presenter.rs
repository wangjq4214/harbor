//! Frame presentation: acquisition policy, wgpu encode sequence, and frame outcomes.

use super::{SharedGpu, WindowSurface, WinitAdapter};
use crate::effects::{ExternalInvalidation, RuntimeEffects};
use crate::renderer::Viewport;
use crate::runtime::Runtime;
use crate::scene::primitive::ExternalDrawGpu;
use crate::winit::scheduler::FrameScheduler;
use crate::winit::surface::SurfaceState;
use std::time::Instant;
use winit::event::WindowEvent;
use winit::window::Window;

/// Owns per-window surface state, frame scheduling, and GPU presentation policy.
pub struct WindowPresenter {
    scheduler: FrameScheduler,
    surface_state: SurfaceState,
}

impl WindowPresenter {
    pub fn new(width: u32, height: u32, scale: f32) -> Self {
        Self {
            scheduler: FrameScheduler::default(),
            surface_state: SurfaceState::new(width, height, scale),
        }
    }

    pub fn from_window(window: &Window) -> Self {
        let size = window.inner_size();
        Self::new(size.width, size.height, window.scale_factor() as f32)
    }

    pub(crate) fn mark_surface_configured(&mut self) {
        self.surface_state.mark_configured();
    }

    #[cfg(test)]
    pub(super) fn can_acquire(&self) -> bool {
        self.surface_state.can_acquire()
    }

    pub fn viewport(&self) -> &Viewport {
        self.surface_state.viewport()
    }

    pub fn set_drawable(&mut self, drawable: bool) -> RuntimeEffects {
        self.scheduler.set_drawable(drawable)
    }

    pub fn fold_effects(&mut self, effects: RuntimeEffects) -> RuntimeEffects {
        self.scheduler.schedule_retaining_ineligibility(effects)
    }

    pub fn invalidate_external(
        &mut self,
        runtime: &mut Runtime,
        work: ExternalInvalidation,
    ) -> RuntimeEffects {
        self.surface_state.reset_recovery_budget();
        self.fold_effects(runtime.invalidate_external(work))
    }

    /// Schedules a repaint for external-surface content changes without
    /// rebuilding the widget tree. Uses `schedule` (not `fold_effects`) so
    /// newly collected `?2026` eligibility replaces prior deferral state.
    pub fn notify_external_surface(
        &mut self,
        runtime: &mut Runtime,
        now: Instant,
    ) -> RuntimeEffects {
        self.surface_state.reset_recovery_budget();
        self.scheduler
            .schedule(runtime.notify_external_surface(now))
    }

    pub fn redraw_requested(&mut self, runtime: &mut Runtime, now: Instant) -> RuntimeEffects {
        self.scheduler.frame_started(runtime.update(now))
    }

    pub fn frame_completed(&mut self, now: Instant) -> RuntimeEffects {
        self.scheduler.frame_completed(now)
    }

    pub fn about_to_wait(
        &mut self,
        runtime: &mut Runtime,
        now: Instant,
        host_deadline: Option<Instant>,
    ) -> RuntimeEffects {
        if self.scheduler.is_drawable() && self.scheduler.redraw_pending() {
            let _ = self.scheduler.consume_due_deadline(now);
            return self.scheduler.about_to_wait(now, host_deadline);
        }
        let due_redraw = self.scheduler.consume_due_deadline(now);
        let mut dirty_effects = runtime.update(now);
        if due_redraw {
            dirty_effects.request_redraw = true;
        }
        let mut scheduled = self.scheduler.schedule(dirty_effects);
        if runtime.has_pending_luminance_readbacks() {
            // Do not strand an in-flight GPU luminance readback when an animation
            // or auto-tone transition hits its settled edge (which emits `Wait`
            // to clear `active`) on the same turn.
            self.scheduler
                .arbitrate_runtime_deadline(now + std::time::Duration::from_millis(8));
        }
        scheduled.control_flow = None;
        self.scheduler
            .about_to_wait(now, host_deadline)
            .merged(&scheduled)
    }

    pub fn request_frame(&mut self) -> RuntimeEffects {
        self.scheduler.request_frame()
    }

    pub fn handle_event_with_size(
        &mut self,
        adapter: &mut WinitAdapter,
        runtime: &mut Runtime,
        event: &WindowEvent,
        physical_size: Option<(u32, u32)>,
    ) -> crate::winit::WinitEventOutcome {
        if let Some(outcome) = self.handle_surface_event(adapter, runtime, event, physical_size) {
            return outcome;
        }
        let mut outcome = adapter.handle_event(runtime, event);
        outcome.effects = self.fold_effects(outcome.effects);
        outcome
    }

    pub fn handle_event(
        &mut self,
        adapter: &mut WinitAdapter,
        runtime: &mut Runtime,
        event: &WindowEvent,
    ) -> crate::winit::WinitEventOutcome {
        self.handle_event_with_size(adapter, runtime, event, None)
    }

    pub(crate) fn handle_surface_event(
        &mut self,
        adapter: &mut WinitAdapter,
        runtime: &mut Runtime,
        event: &WindowEvent,
        physical_size: Option<(u32, u32)>,
    ) -> Option<crate::winit::WinitEventOutcome> {
        match event {
            WindowEvent::Resized(size) => Some(self.handle_surface_transition(
                adapter,
                runtime,
                size.width,
                size.height,
                adapter.scale_factor(),
            )),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                adapter.set_scale_factor(*scale_factor as f32);
                let (width, height) =
                    physical_size.unwrap_or(self.surface_state.viewport().physical_size);
                Some(self.handle_surface_transition(
                    adapter,
                    runtime,
                    width,
                    height,
                    adapter.scale_factor(),
                ))
            }
            WindowEvent::Occluded(occluded) => {
                Some(self.handle_occlusion_transition(adapter, runtime, *occluded))
            }
            _ => None,
        }
    }

    pub(crate) fn handle_occlusion_transition(
        &mut self,
        adapter: &mut WinitAdapter,
        runtime: &mut Runtime,
        occluded: bool,
    ) -> crate::winit::WinitEventOutcome {
        let was_drawable = self.surface_state.can_acquire();
        self.surface_state.set_occluded(occluded);
        let now_drawable = self.surface_state.can_acquire();
        let mut effects = self.set_drawable(now_drawable);
        if was_drawable && !now_drawable {
            adapter.quarantine_active_pointers();
            let canceled =
                runtime.cancel_active_input_ownership(adapter.logical_pointer_position());
            runtime.trim_offscreen_resources();
            effects.merge(self.fold_effects(canceled));
        } else if !was_drawable && now_drawable {
            self.surface_state.reset_recovery_budget();
            effects.merge(self.request_frame());
        }
        crate::winit::WinitEventOutcome::handled(effects)
    }

    pub(crate) fn handle_surface_transition(
        &mut self,
        adapter: &mut WinitAdapter,
        runtime: &mut Runtime,
        width: u32,
        height: u32,
        scale: f32,
    ) -> crate::winit::WinitEventOutcome {
        let was_drawable = self.surface_state.can_acquire();
        let changed = self.surface_state.update(width, height, scale);
        runtime.set_viewport(self.surface_state.viewport().clone());
        let mut effects = self.set_drawable(self.surface_state.can_acquire());
        if was_drawable && !self.surface_state.can_acquire() {
            adapter.quarantine_active_pointers();
            let canceled =
                runtime.cancel_active_input_ownership(adapter.logical_pointer_position());
            runtime.trim_offscreen_resources();
            effects.merge(self.fold_effects(canceled));
        }
        self.surface_state.reset_recovery_budget();
        if changed && self.surface_state.can_acquire() {
            if !was_drawable {
                effects.merge(self.scheduler.schedule(runtime.update(Instant::now())));
            }
            effects.merge(self.request_frame());
        }
        crate::winit::WinitEventOutcome::handled(effects)
    }
    /// Executes one complete integration frame after the runtime update and
    /// before GPU encoding. Hosts use this to register frame-local resources
    /// produced during the update without owning presentation policy.
    pub(crate) fn render_with_prepare<'frame>(
        &mut self,
        runtime: &mut Runtime,
        mut target: WinitFrameTarget<'frame>,
        prepare: impl FnOnce(&mut Runtime),
    ) -> FrameOutcome {
        if !self.surface_state.can_acquire() {
            let mut effects = runtime.poll_luminance_readings(target.device());
            effects.merge(self.redraw_requested(runtime, Instant::now()));
            return FrameOutcome::skipped(effects);
        }

        if self.surface_state.configuration_dirty() {
            target.reconfigure(self.surface_state.viewport());
            self.surface_state.mark_configured();
        }

        // Wait on the swapchain / DXGI frame-latency waitable object *before*
        // sampling animation timestamps, input, or external projections so the
        // frame encodes the freshest possible state instead of lagging by 1 frame.
        let acquisition = classify_surface_texture(target.surface().get_current_texture());
        let mut effects = runtime.poll_luminance_readings(target.device());
        effects.merge(self.redraw_requested(runtime, Instant::now()));
        if matches!(
            acquisition,
            FrameAcquisition::Presented(_) | FrameAcquisition::Suboptimal(_)
        ) {
            prepare(runtime);
        }
        let commit = effects.force_present;
        let reconfigure_after_present = matches!(&acquisition, FrameAcquisition::Suboptimal(_));

        if matches!(&acquisition, FrameAcquisition::RecoveryRequired) {
            target.reconfigure_after_loss(self.surface_state.viewport());
        }

        let outcome = self.finish_acquisition(effects, acquisition, |output| {
            execute_wgpu_frame(runtime, &target, output, commit)
        });

        if reconfigure_after_present {
            target.reconfigure(self.surface_state.viewport());
        }

        outcome
    }

    /// Test seam for acquisition disposition without a native surface.
    ///
    /// Mirrors production recovery/retry policy from [`Self::render`], omitting
    /// only Host-owned surface reconfiguration.
    pub(crate) fn finish_acquisition<T>(
        &mut self,
        effects: RuntimeEffects,
        acquisition: FrameAcquisition<T>,
        present: impl FnOnce(T) -> Result<(), FrameError>,
    ) -> FrameOutcome {
        match acquisition {
            FrameAcquisition::Presented(output) => {
                let outcome = self.finish_presentable(effects, output, false, present);
                if outcome.is_presented() {
                    self.surface_state.reset_recovery_budget();
                }
                outcome
            }
            FrameAcquisition::Suboptimal(output) => {
                let outcome = self.finish_presentable(effects, output, true, present);
                if outcome.is_fatal() || !outcome.is_presented() {
                    return outcome;
                }
                let mut final_effects = outcome.into_effects();
                if self.surface_state.allow_recovery_retry() {
                    final_effects.merge(self.request_frame());
                }
                FrameOutcome::presented_suboptimal(final_effects)
            }
            FrameAcquisition::RecoveryRequired => {
                let mut recovery_effects = effects;
                if self.surface_state.allow_recovery_retry() {
                    recovery_effects.merge(self.request_frame());
                    FrameOutcome::recovery_required(recovery_effects)
                } else {
                    FrameOutcome::fatal(
                        FrameError::presentation(
                            "surface remained lost or outdated after reconfiguration",
                        ),
                        recovery_effects,
                    )
                }
            }
            FrameAcquisition::Skipped => FrameOutcome::skipped(effects),
            FrameAcquisition::Validation => FrameOutcome::fatal(
                FrameError::validation("surface returned a validation error"),
                effects,
            ),
        }
    }

    pub(super) fn finish_presentable<T>(
        &mut self,
        mut effects: RuntimeEffects,
        output: T,
        suboptimal: bool,
        present: impl FnOnce(T) -> Result<(), FrameError>,
    ) -> FrameOutcome {
        if let Err(error) = present(output) {
            return FrameOutcome::fatal(error, effects);
        }
        effects.merge(self.frame_completed(Instant::now()));
        if suboptimal {
            FrameOutcome::presented_suboptimal(effects)
        } else {
            FrameOutcome::presented(effects)
        }
    }
}

/// The acquisition classification used by the frame lifecycle policy.
///
/// Native wgpu statuses are mapped to this private seam before presentation,
/// allowing the policy to be tested without constructing a native Surface.
pub(crate) enum FrameAcquisition<T> {
    Presented(T),
    Suboptimal(T),
    RecoveryRequired,
    Skipped,
    Validation,
}

pub(super) fn classify_surface_texture(
    texture: wgpu::CurrentSurfaceTexture,
) -> FrameAcquisition<wgpu::SurfaceTexture> {
    match texture {
        wgpu::CurrentSurfaceTexture::Success(output) => FrameAcquisition::Presented(output),
        wgpu::CurrentSurfaceTexture::Suboptimal(output) => FrameAcquisition::Suboptimal(output),
        wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
            FrameAcquisition::RecoveryRequired
        }
        wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
            FrameAcquisition::Skipped
        }
        wgpu::CurrentSurfaceTexture::Validation => FrameAcquisition::Validation,
    }
}

/// Runs the fixed GPU operation sequence for a presentable frame.
///
/// Keeping the sequence closure-driven makes the ordering contract testable
/// without constructing a native window or surface.
pub(super) fn execute_presented_frame<T, V, C, E>(
    acquire: impl FnOnce() -> Result<T, E>,
    create_view: impl FnOnce(&T) -> V,
    encode: impl FnOnce(V) -> Result<C, E>,
    submit: impl FnOnce(C),
    notify: impl FnOnce(),
    present: impl FnOnce(T),
) -> Result<(), E> {
    let texture = acquire()?;
    let view = create_view(&texture);
    let command = encode(view)?;
    submit(command);
    notify();
    present(texture);
    Ok(())
}

pub(super) fn execute_wgpu_frame(
    runtime: &mut Runtime,
    target: &WinitFrameTarget<'_>,
    output: wgpu::SurfaceTexture,
    commit: bool,
) -> Result<(), FrameError> {
    let clear_color = frame_clear_color(
        frame_clear_rgba(runtime.has_external_draws()),
        target.alpha_mode(),
    );
    let supports_copy_src = target.supports_copy_src();
    let viewport = runtime
        .current_viewport()
        .cloned()
        .unwrap_or_else(|| Viewport::new(1, 1, 1.0));
    let res = execute_presented_frame(
        || Ok(output),
        |output| {
            let texture = supports_copy_src.then(|| output.texture.clone());
            let view = output
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            (texture, view)
        },
        |(texture, view)| {
            let mut encoder =
                target
                    .device()
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("harbor main frame encoder"),
                    });
            runtime.encode_frame(
                ExternalDrawGpu::new(target.device(), target.queue(), target.format()),
                &mut encoder,
                crate::renderer::FrameTarget {
                    view: &view,
                    clear_color,
                    copy_source: texture.as_ref(),
                },
                viewport,
                commit,
            );
            Ok(encoder.finish())
        },
        |command| {
            target.queue().submit(Some(command));
        },
        || target.window().pre_present_notify(),
        |output| target.queue().present(output),
    );
    if res.is_ok() {
        runtime.on_frame_submitted();
    }
    res
}

/// Selects the frame clear color for a runtime.
///
/// Runtimes that own external draws (e.g. the main window) clear transparently
/// so host-owned fills and the compositor backdrop remain visible; plain widget
/// runtimes (e.g. the confirmation dialog) keep an opaque black clear.
pub(super) fn frame_clear_rgba(has_external_draws: bool) -> [f32; 4] {
    if has_external_draws {
        [0.0, 0.0, 0.0, 0.0]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// Converts a straight-alpha RGBA clear value into the representation
/// required by the configured surface compositing mode.
pub(super) fn frame_clear_color(
    rgba: [f32; 4],
    alpha_mode: wgpu::CompositeAlphaMode,
) -> wgpu::Color {
    let a = rgba[3] as f64;
    let (r, g, b) = (rgba[0] as f64, rgba[1] as f64, rgba[2] as f64);
    if alpha_mode == wgpu::CompositeAlphaMode::PreMultiplied {
        wgpu::Color {
            r: r * a,
            g: g * a,
            b: b * a,
            a,
        }
    } else {
        wgpu::Color { r, g, b, a }
    }
}

/// Borrowed host resources valid for one frame.
///
/// This internal target borrows widget-owned shared GPU resources and one mutable window
/// surface. It is consumed by an internal frame call and cannot be retained by the runtime or adapter.
pub(crate) struct WinitFrameTarget<'frame> {
    window: &'frame Window,
    gpu: &'frame SharedGpu,
    surface: &'frame mut WindowSurface,
}

impl<'frame> WinitFrameTarget<'frame> {
    pub(crate) fn new(
        window: &'frame Window,
        gpu: &'frame SharedGpu,
        surface: &'frame mut WindowSurface,
    ) -> Self {
        Self {
            window,
            gpu,
            surface,
        }
    }

    pub(crate) fn reconfigure(&mut self, viewport: &Viewport) {
        assert!(
            viewport.is_drawable(),
            "refusing zero-sized surface configure"
        );
        self.surface
            .configure_size(self.gpu, viewport.physical_size.0, viewport.physical_size.1);
    }

    pub(crate) fn reconfigure_after_loss(&mut self, viewport: &Viewport) {
        assert!(
            viewport.is_drawable(),
            "refusing zero-sized surface configure"
        );
        self.surface.reconfigure_after_loss(
            self.gpu,
            viewport.physical_size.0,
            viewport.physical_size.1,
        );
    }

    pub(crate) fn window(&self) -> &'frame Window {
        self.window
    }

    pub(crate) fn surface(&self) -> &wgpu::Surface<'static> {
        self.surface.surface()
    }

    pub(crate) fn device(&self) -> &'frame wgpu::Device {
        self.gpu.device()
    }

    pub(crate) fn queue(&self) -> &'frame wgpu::Queue {
        self.gpu.queue()
    }

    pub(crate) fn format(&self) -> wgpu::TextureFormat {
        self.surface.format()
    }

    pub(crate) fn alpha_mode(&self) -> wgpu::CompositeAlphaMode {
        self.surface.alpha_mode()
    }

    pub(crate) fn supports_copy_src(&self) -> bool {
        self.surface.supports_copy_src()
    }
}

/// The host-visible result of one attempted frame.
#[derive(Clone, Debug, PartialEq)]
pub enum FrameOutcome {
    Presented(RuntimeEffects),
    PresentedSuboptimal(RuntimeEffects),
    Skipped(RuntimeEffects),
    RecoveryRequired(RuntimeEffects),
    Fatal(FrameError, RuntimeEffects),
}

impl FrameOutcome {
    pub const fn presented(effects: RuntimeEffects) -> Self {
        Self::Presented(effects)
    }

    pub const fn presented_suboptimal(effects: RuntimeEffects) -> Self {
        Self::PresentedSuboptimal(effects)
    }

    pub const fn skipped(effects: RuntimeEffects) -> Self {
        Self::Skipped(effects)
    }

    pub const fn recovery_required(effects: RuntimeEffects) -> Self {
        Self::RecoveryRequired(effects)
    }

    pub const fn fatal(error: FrameError, effects: RuntimeEffects) -> Self {
        Self::Fatal(error, effects)
    }

    pub const fn effects(&self) -> &RuntimeEffects {
        match self {
            Self::Presented(effects)
            | Self::PresentedSuboptimal(effects)
            | Self::Skipped(effects)
            | Self::RecoveryRequired(effects)
            | Self::Fatal(_, effects) => effects,
        }
    }

    pub fn into_effects(self) -> RuntimeEffects {
        match self {
            Self::Presented(effects)
            | Self::PresentedSuboptimal(effects)
            | Self::Skipped(effects)
            | Self::RecoveryRequired(effects)
            | Self::Fatal(_, effects) => effects,
        }
    }

    pub const fn is_fatal(&self) -> bool {
        matches!(self, Self::Fatal(_, _))
    }

    pub const fn is_presented(&self) -> bool {
        matches!(self, Self::Presented(_) | Self::PresentedSuboptimal(_))
    }

    pub const fn is_suboptimal(&self) -> bool {
        matches!(self, Self::PresentedSuboptimal(_))
    }

    pub const fn is_recovery_required(&self) -> bool {
        matches!(self, Self::RecoveryRequired(_))
    }

    pub const fn fatal_error(&self) -> Option<&FrameError> {
        match self {
            Self::Fatal(error, _) => Some(error),
            _ => None,
        }
    }
}

/// A fatal presentation failure for the host to diagnose and handle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameError {
    SharedGpu(super::GpuFault),
    OutOfMemory,
    DeviceLost,
    Validation(String),
    Presentation(String),
    Other(String),
}

impl FrameError {
    pub const fn out_of_memory() -> Self {
        Self::OutOfMemory
    }

    pub const fn device_lost() -> Self {
        Self::DeviceLost
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self::Validation(message.into())
    }

    pub fn presentation(message: impl Into<String>) -> Self {
        Self::Presentation(message.into())
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self::Other(message.into())
    }
}

#[cfg(test)]
mod tests {
    use super::{frame_clear_color, frame_clear_rgba};
    use wgpu::CompositeAlphaMode;

    #[test]
    fn should_clear_transparently_when_runtime_owns_external_draws() {
        assert_eq!(frame_clear_rgba(true), [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn should_clear_opaque_black_when_runtime_has_no_external_draws() {
        assert_eq!(frame_clear_rgba(false), [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn should_premultiply_external_appearance_for_premultiplied_surface() {
        let color = frame_clear_color([0.36, 0.20, 0.08, 0.25], CompositeAlphaMode::PreMultiplied);

        assert_eq!(color.r, 0.36_f32 as f64 * 0.25_f32 as f64);
        assert_eq!(color.g, 0.20_f32 as f64 * 0.25_f32 as f64);
        assert_eq!(color.b, 0.08_f32 as f64 * 0.25_f32 as f64);
        assert_eq!(color.a, 0.25);
    }

    #[test]
    fn should_preserve_external_appearance_for_postmultiplied_surface() {
        let color = frame_clear_color([0.36, 0.20, 0.08, 0.25], CompositeAlphaMode::PostMultiplied);

        assert_eq!(color.r, 0.36_f32 as f64);
        assert_eq!(color.g, 0.20_f32 as f64);
        assert_eq!(color.b, 0.08_f32 as f64);
        assert_eq!(color.a, 0.25_f32 as f64);
    }

    #[test]
    fn opaque_fallback_is_not_darkened_by_premultiplication() {
        let color = frame_clear_color([0.36, 0.20, 0.08, 1.0], CompositeAlphaMode::PreMultiplied);

        assert_eq!(color.r, 0.36_f32 as f64);
        assert_eq!(color.g, 0.20_f32 as f64);
        assert_eq!(color.b, 0.08_f32 as f64);
        assert_eq!(color.a, 1.0_f32 as f64);
    }
}
