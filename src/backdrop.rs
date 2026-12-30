//! Platform/version-agnostic main-window backdrop backends (ADR 0027).
//!
//! The host selects one backend once at bootstrap through [`select_backend`]
//! and then only talks to the boxed [`WindowBackdropBackend`] contract. Every
//! Windows version detail (Windows App SDK runtime, accent policy, DWM state)
//! stays inside this module and its `wasdk` submodule.
//!
//! Two window responsibilities remain host-level by design (ADR 0024/0027):
//! caption suppression ([`crate::chrome::suppress_caption_title_and_icon`]) and the
//! pre-surface GDI fallback paint, both of which are window chrome rather
//! than backdrop composition.

#[cfg(target_os = "windows")]
pub(crate) mod wasdk;

use std::cell::RefCell;
use std::rc::Rc;
#[cfg(target_os = "windows")]
use windows_core::w;

use harbor_app::workspace::{ResolvedAppearance, ResolvedAppearancePreset};
use harbor_config::WindowBackdropStyle;
use harbor_terminal::render::alpha_mode_supports_transparency;
use harbor_widget::winit::{WindowPlatformHooks, WindowSurfaceInfo};
use winit::{
    dpi::LogicalSize,
    window::{Theme, Window, WindowAttributes},
};

#[cfg(not(target_os = "windows"))]
use crate::chrome::harbor_window_icon;
#[cfg(target_os = "windows")]
use crate::chrome::{
    harbor_big_window_icon, harbor_small_window_icon, paint_gdi_background,
    suppress_caption_title_and_icon, win32_hwnd,
};

/// Which tier of the Windows backdrop fallback chain is active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BackdropTier {
    /// Windows App SDK `DesktopAcrylicController` acrylic.
    WasdkAcrylic,
    /// DWM `DWMSBT_TRANSIENTWINDOW` acrylic on Windows 11.
    DwmTransientAcrylic,
    /// Legacy accent-policy acrylic.
    AccentPolicyAcrylic,
    /// No compositor backdrop.
    OpaqueFallback,
}

/// The result of applying a backdrop, consumed by the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BackdropStatus {
    pub(crate) tier: BackdropTier,
    pub(crate) backdrop_available: bool,
}

/// Derives the compositor backdrop tint & opaque fallback RGB for a resolved appearance.
pub(crate) fn backdrop_style_for_appearance(resolved: ResolvedAppearance) -> WindowBackdropStyle {
    match resolved.preset {
        ResolvedAppearancePreset::Dark => WindowBackdropStyle::default(),
        ResolvedAppearancePreset::Light => WindowBackdropStyle {
            tint_rgb: [0.97, 0.98, 0.99],
            tint_opacity: 0.62,
            luminosity_opacity: 0.92,
            fallback: [0.941, 0.949, 0.961],
        },
        ResolvedAppearancePreset::HighContrast => WindowBackdropStyle {
            tint_rgb: [0.0, 0.0, 0.0],
            tint_opacity: 1.0,
            luminosity_opacity: 1.0,
            fallback: [0.0, 0.0, 0.0],
        },
    }
}

/// Capability: apply the unified window backdrop tint and update it dynamically.
///
/// [`configure_attributes`](Self::configure_attributes) runs before window
/// creation; [`apply`](Self::apply) runs after the window exists.
pub(crate) trait WindowBackdropBackend {
    fn configure_attributes(&self, attrs: WindowAttributes) -> WindowAttributes;
    fn apply(&self, window: &Window, style: &WindowBackdropStyle) -> BackdropStatus;
    fn reacts_to_window_active(&self) -> bool {
        false
    }
    fn update_appearance(
        &self,
        window: &Window,
        style: &WindowBackdropStyle,
        resolved: ResolvedAppearance,
    ) -> BackdropStatus {
        let _ = (window, style, resolved);
        BackdropStatus {
            tier: BackdropTier::OpaqueFallback,
            backdrop_available: false,
        }
    }
}

/// Shared handle allowing `Shell` to adjust backdrop behavior live after window creation.
#[derive(Clone, Default)]
pub(crate) struct BackdropControllerHandle {
    inner: Rc<RefCell<Option<LiveBackdropState>>>,
}

struct LiveBackdropState {
    backend: Box<dyn WindowBackdropBackend>,
    status: BackdropStatus,
    surface_supports_transparency: bool,
    applied_theme: Option<Theme>,
    applied_appearance: Option<ResolvedAppearance>,
    applied_fallback_fill: Option<[f32; 3]>,
}

fn should_reapply_window_theme(applied: Option<Theme>, target: Theme) -> bool {
    applied != Some(target)
}

fn appearance_requires_backend_update(
    applied: Option<ResolvedAppearance>,
    target: ResolvedAppearance,
    reacts_to_window_active: bool,
) -> bool {
    let Some(prev) = applied else {
        return true;
    };
    if reacts_to_window_active {
        prev != target
    } else {
        prev.preset != target.preset
            || prev.reduced_transparency != target.reduced_transparency
            || prev.reduced_motion != target.reduced_motion
            || prev.software_renderer != target.software_renderer
    }
}

impl BackdropControllerHandle {
    pub(crate) fn reconcile_appearance(
        &self,
        window: &Window,
        resolved: ResolvedAppearance,
    ) -> bool {
        let mut borrow = self.inner.borrow_mut();
        let Some(live) = borrow.as_mut() else {
            return false;
        };
        let style = backdrop_style_for_appearance(resolved);
        let target_theme = match resolved.preset {
            ResolvedAppearancePreset::Light => Theme::Light,
            ResolvedAppearancePreset::Dark | ResolvedAppearancePreset::HighContrast => Theme::Dark,
        };
        let theme_changed = should_reapply_window_theme(live.applied_theme, target_theme);
        if theme_changed {
            window.set_theme(Some(target_theme));
            #[cfg(target_os = "windows")]
            {
                suppress_caption_title_and_icon(window);
                let _ = apply_dwm_immersive_dark_mode(window, target_theme == Theme::Dark);
            }
            live.applied_theme = Some(target_theme);
        }
        if appearance_requires_backend_update(
            live.applied_appearance,
            resolved,
            live.backend.reacts_to_window_active(),
        ) {
            live.status = live.backend.update_appearance(window, &style, resolved);
            live.applied_appearance = Some(resolved);
        }
        let effective_available = !resolved.opaque_surfaces()
            && live.status.backdrop_available
            && live.surface_supports_transparency;
        #[cfg(target_os = "windows")]
        if effective_available {
            live.applied_fallback_fill = None;
            if theme_changed {
                let _ = extend_dwm_frame_into_client_area(window);
                let _ = clear_dwm_caption_color(window);
            }
        } else if live.applied_fallback_fill != Some(style.fallback) {
            paint_gdi_background(window, style.fallback);
            live.applied_fallback_fill = Some(style.fallback);
        }
        effective_available
    }
}

/// Application-owned platform policy for the main native window.
pub(crate) struct MainWindowPlatformHooks {
    backend: RefCell<Option<Box<dyn WindowBackdropBackend>>>,
    style: WindowBackdropStyle,
    initial_bounds: Option<crate::window_state::WindowRect>,
    controller: BackdropControllerHandle,
}

impl MainWindowPlatformHooks {
    pub(crate) fn new(backend: Box<dyn WindowBackdropBackend>, style: WindowBackdropStyle) -> Self {
        Self {
            backend: RefCell::new(Some(backend)),
            style,
            initial_bounds: None,
            controller: BackdropControllerHandle::default(),
        }
    }

    pub(crate) fn with_initial_bounds(
        mut self,
        initial_bounds: Option<crate::window_state::WindowRect>,
    ) -> Self {
        self.initial_bounds = initial_bounds;
        self
    }

    pub(crate) fn controller(&self) -> BackdropControllerHandle {
        self.controller.clone()
    }
}

/// Backdrop state retained for the complete host lifetime.
pub(crate) struct MainWindowPlatformState {
    controller: BackdropControllerHandle,
    status: BackdropStatus,
}

impl WindowPlatformHooks for MainWindowPlatformHooks {
    type Setup = MainWindowPlatformState;

    fn configure_attributes(
        &self,
        attributes: WindowAttributes,
    ) -> anyhow::Result<WindowAttributes> {
        let mut attributes = attributes
            .with_title("Harbor")
            .with_inner_size(LogicalSize::new(1200.0, 600.0))
            .with_theme(Some(Theme::Dark))
            .with_visible(false);
        if let Some(bounds) = self.initial_bounds {
            attributes =
                attributes.with_position(winit::dpi::PhysicalPosition::new(bounds.x, bounds.y));
        }
        #[cfg(not(target_os = "windows"))]
        {
            attributes = attributes.with_window_icon(harbor_window_icon());
        }
        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attributes = attributes
                .with_window_icon(harbor_small_window_icon(None))
                .with_taskbar_icon(harbor_big_window_icon(None));
        }
        let backend = self.backend.borrow();
        let backend = backend
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("main window platform hooks were already consumed"))?;
        Ok(backend.configure_attributes(attributes))
    }

    fn window_created(&self, window: &Window) -> anyhow::Result<Self::Setup> {
        if let Some(bounds) = self.initial_bounds {
            crate::window_state::apply_normal_window_bounds(window, bounds);
        }
        // Winit 0.30 emits composition commits only after IME is explicitly enabled.
        window.set_ime_allowed(true);
        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowExtWindows;
            suppress_caption_title_and_icon(window);
            // Caption theming may reset both HWND icon slots, so restore them afterward.
            window.set_window_icon(harbor_small_window_icon(Some(window)));
            window.set_taskbar_icon(harbor_big_window_icon(Some(window)));
        }
        let backend =
            self.backend.borrow_mut().take().ok_or_else(|| {
                anyhow::anyhow!("main window platform hooks were already consumed")
            })?;
        let status = backend.apply(window, &self.style);
        #[cfg(target_os = "windows")]
        {
            let _ = apply_dwm_immersive_dark_mode(window, true);
            let _ = clear_dwm_caption_color(window);
        }
        *self.controller.inner.borrow_mut() = Some(LiveBackdropState {
            backend,
            status,
            surface_supports_transparency: false,
            applied_theme: Some(Theme::Dark),
            applied_appearance: None,
            applied_fallback_fill: None,
        });
        Ok(MainWindowPlatformState {
            controller: self.controller.clone(),
            status,
        })
    }

    fn surface_ready(
        &self,
        window: &Window,
        setup: &mut Self::Setup,
        surface: WindowSurfaceInfo,
    ) -> anyhow::Result<bool> {
        let surface_transparent = alpha_mode_supports_transparency(surface.alpha_mode);
        if let Some(live) = setup.controller.inner.borrow_mut().as_mut() {
            live.surface_supports_transparency = surface_transparent;
        }
        let backdrop_available = setup.status.backdrop_available && surface_transparent;
        #[cfg(target_os = "windows")]
        if !backdrop_available {
            paint_gdi_background(window, self.style.fallback);
            if let Some(live) = setup.controller.inner.borrow_mut().as_mut() {
                live.applied_fallback_fill = Some(self.style.fallback);
            }
        }
        tracing::info!(
            backdrop_available = backdrop_available,
            tier = ?setup.status.tier,
            alpha_mode = ?surface.alpha_mode,
            "main window backdrop selected"
        );
        Ok(backdrop_available)
    }
}

/// Selects a backend for the given OS facts without touching any platform API.
pub(crate) fn select_backend(build: u32, wasdk_ok: bool) -> Box<dyn WindowBackdropBackend> {
    #[cfg(target_os = "windows")]
    match selected_tier(build, wasdk_ok) {
        BackdropTier::WasdkAcrylic => Box::new(WasdkAcrylicBackend::new()),
        BackdropTier::DwmTransientAcrylic => Box::new(DwmTransientAcrylicBackend),
        BackdropTier::AccentPolicyAcrylic => Box::new(AccentPolicyBackend),
        BackdropTier::OpaqueFallback => Box::new(OpaqueBackend),
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (build, wasdk_ok);
        Box::new(OpaqueBackend)
    }
}

/// Pure tier classification shared by the selector and its tests.
pub(crate) fn selected_tier(build: u32, wasdk_ok: bool) -> BackdropTier {
    #[cfg(target_os = "windows")]
    {
        if build == 0 {
            return BackdropTier::OpaqueFallback;
        }
        if wasdk_ok {
            return BackdropTier::WasdkAcrylic;
        }
        if build >= 22_621 {
            return BackdropTier::DwmTransientAcrylic;
        }
        BackdropTier::AccentPolicyAcrylic
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (build, wasdk_ok);
        BackdropTier::OpaqueFallback
    }
}

/// Probes the Windows App SDK runtime and reports tier-1 availability.
pub(crate) fn wasdk_available() -> bool {
    #[cfg(target_os = "windows")]
    {
        wasdk::try_initialize()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Cross-platform OS build probe; `0` outside Windows or when probing fails.
pub(crate) fn os_build() -> u32 {
    #[cfg(target_os = "windows")]
    {
        windows_os_build()
    }
    #[cfg(not(target_os = "windows"))]
    {
        0
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn windows_os_build() -> u32 {
    #[repr(C)]
    struct OsVersionInfoW {
        dw_os_version_info_size: u32,
        dw_major_version: u32,
        dw_minor_version: u32,
        dw_build_number: u32,
        dw_platform_id: u32,
        sz_csd_version: [u16; 128],
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
    }

    let mut info = OsVersionInfoW {
        dw_os_version_info_size: std::mem::size_of::<OsVersionInfoW>() as u32,
        dw_major_version: 0,
        dw_minor_version: 0,
        dw_build_number: 0,
        dw_platform_id: 0,
        sz_csd_version: [0; 128],
    };
    // STATUS_SUCCESS == 0
    let status = unsafe { RtlGetVersion(&mut info) };
    if status == 0 { info.dw_build_number } else { 0 }
}

/// Packs the style tint into the ABGR `GradientColor` dword for accent policy.
#[cfg(target_os = "windows")]
fn style_tint_abgr(style: &WindowBackdropStyle) -> u32 {
    let to_byte = |channel: f32| (channel.clamp(0.0, 1.0) * 255.0).round() as u32;
    let r = to_byte(style.tint_rgb[0]);
    let g = to_byte(style.tint_rgb[1]);
    let b = to_byte(style.tint_rgb[2]);
    let a = to_byte(style.tint_opacity);
    (a << 24) | (b << 16) | (g << 8) | r
}

// ── Tier 1: Windows App SDK DesktopAcrylicController ────────────────────────

#[cfg(target_os = "windows")]
enum WasdkState {
    UninitializedOrOpaque,
    Active(wasdk::AcrylicState),
    FallbackAccentPolicy,
}

/// Keeps the controller and its desktop target alive for the window lifetime.
#[cfg(target_os = "windows")]
pub(crate) struct WasdkAcrylicBackend {
    state: RefCell<WasdkState>,
}

#[cfg(target_os = "windows")]
impl WasdkAcrylicBackend {
    pub(crate) fn new() -> Self {
        Self {
            state: RefCell::new(WasdkState::UninitializedOrOpaque),
        }
    }

    fn take_active(&self) -> Option<wasdk::AcrylicState> {
        let mut guard = self.state.borrow_mut();
        match std::mem::replace(&mut *guard, WasdkState::UninitializedOrOpaque) {
            WasdkState::Active(state) => Some(state),
            other => {
                *guard = other;
                None
            }
        }
    }
}

#[cfg(target_os = "windows")]
impl WindowBackdropBackend for WasdkAcrylicBackend {
    fn configure_attributes(&self, attrs: WindowAttributes) -> WindowAttributes {
        use winit::platform::windows::WindowAttributesExtWindows;
        attrs
            .with_transparent(true)
            .with_no_redirection_bitmap(true)
    }

    fn apply(&self, window: &Window, style: &WindowBackdropStyle) -> BackdropStatus {
        let frame_extended = extend_dwm_frame_into_client_area(window);
        let controller_applied = frame_extended
            && match wasdk::apply_controller(window, style) {
                Ok(state) => {
                    *self.state.borrow_mut() = WasdkState::Active(state);
                    true
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        "Windows App SDK acrylic failed; falling back to accent policy"
                    );
                    *self.state.borrow_mut() = WasdkState::FallbackAccentPolicy;
                    false
                }
            };
        if controller_applied {
            return BackdropStatus {
                tier: BackdropTier::WasdkAcrylic,
                backdrop_available: true,
            };
        }
        *self.state.borrow_mut() = WasdkState::FallbackAccentPolicy;
        accent_policy_status(window, style)
    }

    fn reacts_to_window_active(&self) -> bool {
        true
    }

    fn update_appearance(
        &self,
        window: &Window,
        style: &WindowBackdropStyle,
        resolved: ResolvedAppearance,
    ) -> BackdropStatus {
        let opaque = resolved.opaque_surfaces();
        let is_light = resolved.preset == ResolvedAppearancePreset::Light;
        if opaque {
            if let Some(state) = self.take_active() {
                state.teardown(window);
            }
            let _ = apply_accent_disabled_backdrop(window);
            return BackdropStatus {
                tier: BackdropTier::OpaqueFallback,
                backdrop_available: false,
            };
        }
        enum UpdateOutcome {
            Updated,
            NeedsReapply,
            Uninitialized,
            Fallback,
        }
        let outcome = match &*self.state.borrow() {
            WasdkState::Active(state) => {
                if state
                    .update(style, is_light, false, resolved.window_active)
                    .is_ok()
                {
                    UpdateOutcome::Updated
                } else {
                    UpdateOutcome::NeedsReapply
                }
            }
            WasdkState::UninitializedOrOpaque => UpdateOutcome::Uninitialized,
            WasdkState::FallbackAccentPolicy => UpdateOutcome::Fallback,
        };
        match outcome {
            UpdateOutcome::Updated => BackdropStatus {
                tier: BackdropTier::WasdkAcrylic,
                backdrop_available: true,
            },
            UpdateOutcome::NeedsReapply => {
                if let Some(old) = self.take_active() {
                    old.teardown(window);
                }
                self.apply(window, style)
            }
            UpdateOutcome::Uninitialized => {
                let applied = self.apply(window, style);
                if let WasdkState::Active(state) = &*self.state.borrow() {
                    let _ = state.update(style, is_light, false, resolved.window_active);
                }
                applied
            }
            UpdateOutcome::Fallback => accent_policy_status(window, style),
        }
    }
}
// ── Tier 2: DWM TransientWindow acrylic ─────────────────────────────────────

/// Restores the native Windows 11 acrylic path when the App Runtime is absent.
#[cfg(target_os = "windows")]
pub(crate) struct DwmTransientAcrylicBackend;

#[cfg(target_os = "windows")]
impl WindowBackdropBackend for DwmTransientAcrylicBackend {
    fn configure_attributes(&self, attrs: WindowAttributes) -> WindowAttributes {
        use winit::platform::windows::{BackdropType, WindowAttributesExtWindows};
        attrs
            .with_transparent(true)
            .with_no_redirection_bitmap(true)
            .with_system_backdrop(BackdropType::TransientWindow)
            .with_title_background_color(None)
    }

    fn apply(&self, window: &Window, style: &WindowBackdropStyle) -> BackdropStatus {
        let transient_available =
            extend_dwm_frame_into_client_area(window) && transient_window_backdrop_applied(window);
        if transient_available {
            return BackdropStatus {
                tier: BackdropTier::DwmTransientAcrylic,
                backdrop_available: true,
            };
        }

        tracing::warn!("DWM transient acrylic unavailable; falling back to accent policy");
        accent_policy_status(window, style)
    }

    fn update_appearance(
        &self,
        window: &Window,
        style: &WindowBackdropStyle,
        resolved: ResolvedAppearance,
    ) -> BackdropStatus {
        if resolved.opaque_surfaces() {
            let _ = set_dwm_system_backdrop(window, DWMSBT_NONE);
            return BackdropStatus {
                tier: BackdropTier::OpaqueFallback,
                backdrop_available: false,
            };
        }
        let _ = set_dwm_system_backdrop(window, DWMSBT_TRANSIENTWINDOW);
        let _ = clear_dwm_caption_color(window);
        self.apply(window, style)
    }
}

// ── Tier 3: accent-policy acrylic ───────────────────────────────────────────

/// Windows 10 accent-policy acrylic migrated from the old app.rs bootstrap.
#[cfg(target_os = "windows")]
pub(crate) struct AccentPolicyBackend;

#[cfg(target_os = "windows")]
impl WindowBackdropBackend for AccentPolicyBackend {
    fn configure_attributes(&self, attrs: WindowAttributes) -> WindowAttributes {
        use winit::platform::windows::WindowAttributesExtWindows;
        attrs
            .with_transparent(true)
            .with_no_redirection_bitmap(true)
    }

    fn apply(&self, window: &Window, style: &WindowBackdropStyle) -> BackdropStatus {
        accent_policy_status(window, style)
    }

    fn update_appearance(
        &self,
        window: &Window,
        style: &WindowBackdropStyle,
        resolved: ResolvedAppearance,
    ) -> BackdropStatus {
        if resolved.opaque_surfaces() {
            let _ = apply_accent_disabled_backdrop(window);
            return BackdropStatus {
                tier: BackdropTier::OpaqueFallback,
                backdrop_available: false,
            };
        }
        accent_policy_status(window, style)
    }
}

/// Applies tier-2 accent-policy acrylic and reports whether it is live.
#[cfg(target_os = "windows")]
fn apply_accent_policy(window: &Window, style: &WindowBackdropStyle) -> bool {
    extend_dwm_frame_into_client_area(window)
        && apply_acrylic_accent_backdrop(window, style_tint_abgr(style))
        && dwm_composition_enabled()
}

/// Applies tier-2 accent-policy acrylic and constructs the resulting backdrop status.
#[cfg(target_os = "windows")]
fn accent_policy_status(window: &Window, style: &WindowBackdropStyle) -> BackdropStatus {
    let accent_available = apply_accent_policy(window, style);
    BackdropStatus {
        tier: if accent_available {
            BackdropTier::AccentPolicyAcrylic
        } else {
            BackdropTier::OpaqueFallback
        },
        backdrop_available: accent_available,
    }
}

/// Extends the DWM frame through the client area so transparent
/// DirectComposition pixels reveal the configured system backdrop.
#[cfg(target_os = "windows")]
fn extend_dwm_frame_into_client_area(window: &Window) -> bool {
    #[repr(C)]
    struct Margins {
        left: i32,
        right: i32,
        top: i32,
        bottom: i32,
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmExtendFrameIntoClientArea(hwnd: isize, margins: *const Margins) -> i32;
    }

    let Some(hwnd) = win32_hwnd(window) else {
        tracing::warn!("DWM frame extension skipped: Win32 window handle unavailable");
        return false;
    };
    let margins = Margins {
        left: -1,
        right: -1,
        top: -1,
        bottom: -1,
    };
    let result = unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) };
    if result != 0 {
        tracing::warn!(result, "DwmExtendFrameIntoClientArea failed");
        false
    } else {
        true
    }
}

/// Reports whether the Desktop Window Manager composition service is active.
#[cfg(target_os = "windows")]
fn dwm_composition_enabled() -> bool {
    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmIsCompositionEnabled(enabled: *mut i32) -> i32;
    }

    let mut enabled = 0_i32;
    let result = unsafe { DwmIsCompositionEnabled(&mut enabled) };
    result == 0 && enabled != 0
}

#[cfg(target_os = "windows")]
const DWMWA_USE_IMMERSIVE_DARK_MODE_PRE_20H1: u32 = 19;
#[cfg(target_os = "windows")]
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
#[cfg(target_os = "windows")]
const DWMWA_CAPTION_COLOR: u32 = 35;
#[cfg(target_os = "windows")]
const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
#[cfg(target_os = "windows")]
const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
#[cfg(target_os = "windows")]
const DWMSBT_NONE: u32 = 1;
#[cfg(target_os = "windows")]
const DWMSBT_TRANSIENTWINDOW: u32 = 3;

/// Verifies that DWM accepted the requested TransientWindow acrylic backdrop.
#[cfg(target_os = "windows")]
fn transient_window_backdrop_applied(window: &Window) -> bool {
    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmGetWindowAttribute(
            hwnd: isize,
            attribute: u32,
            value: *mut core::ffi::c_void,
            size: u32,
        ) -> i32;
    }

    if !dwm_composition_enabled() {
        tracing::warn!("transient acrylic skipped: DWM composition is disabled");
        return false;
    }
    let Some(hwnd) = win32_hwnd(window) else {
        tracing::warn!("transient acrylic verification skipped: Win32 window handle unavailable");
        return false;
    };

    let mut backdrop_type = 0_u32;
    let result = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&mut backdrop_type as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    if result != 0 {
        tracing::warn!(result, "DwmGetWindowAttribute failed for transient acrylic");
        return false;
    }
    backdrop_type == DWMSBT_TRANSIENTWINDOW
}

/// `WCA_ACCENT_POLICY` attribute for `SetWindowCompositionAttribute`.
#[cfg(target_os = "windows")]
const WCA_ACCENT_POLICY: u32 = 19;
/// Enables acrylic blur behind the window via accent policy.
#[cfg(target_os = "windows")]
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;

#[cfg(target_os = "windows")]
fn dwm_set_u32_attribute(window: &Window, attribute: u32, value: u32) -> bool {
    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: isize,
            attribute: u32,
            value: *const core::ffi::c_void,
            size: u32,
        ) -> i32;
    }

    let Some(hwnd) = win32_hwnd(window) else {
        return false;
    };
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attribute,
            (&value as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        ) == 0
    }
}

#[cfg(target_os = "windows")]
fn apply_dwm_immersive_dark_mode(window: &Window, dark: bool) -> bool {
    let value = u32::from(dark);
    dwm_set_u32_attribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, value)
        || dwm_set_u32_attribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE_PRE_20H1, value)
}

#[cfg(target_os = "windows")]
fn clear_dwm_caption_color(window: &Window) -> bool {
    dwm_set_u32_attribute(window, DWMWA_CAPTION_COLOR, DWMWA_COLOR_NONE)
}

#[cfg(target_os = "windows")]
fn set_dwm_system_backdrop(window: &Window, backdrop_type: u32) -> bool {
    dwm_set_u32_attribute(window, DWMWA_SYSTEMBACKDROP_TYPE, backdrop_type)
}

/// Applies accent-policy Acrylic on `window` using the packed tint gradient.
///
/// Missing HWND, an absent export, or API failure is logged and ignored.
#[cfg(target_os = "windows")]
fn apply_accent_disabled_backdrop(window: &Window) -> bool {
    apply_accent_policy_mode(window, 0, 0)
}

#[cfg(target_os = "windows")]
fn apply_acrylic_accent_backdrop(window: &Window, gradient_abgr: u32) -> bool {
    apply_accent_policy_mode(window, ACCENT_ENABLE_ACRYLICBLURBEHIND, gradient_abgr)
}

#[cfg(target_os = "windows")]
fn apply_accent_policy_mode(window: &Window, accent_state: u32, gradient_abgr: u32) -> bool {
    #[repr(C)]
    struct AccentPolicy {
        accent_state: u32,
        accent_flags: u32,
        gradient_color: u32,
        animation_id: u32,
    }

    #[repr(C)]
    struct WindowCompositionAttribData {
        attrib: u32,
        pv_data: *mut AccentPolicy,
        cb_data: usize,
    }

    type SetWindowCompositionAttributeFn =
        unsafe extern "system" fn(isize, *mut WindowCompositionAttribData) -> i32;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> isize;
        fn GetProcAddress(module: isize, proc_name: *const std::ffi::c_char) -> *const ();
    }

    let Some(hwnd) = win32_hwnd(window) else {
        tracing::warn!("accent acrylic skipped: Win32 window handle unavailable");
        return false;
    };
    let user32 = unsafe { GetModuleHandleW(w!("user32.dll").as_ptr()) };
    if user32 == 0 {
        tracing::warn!("accent acrylic skipped: user32.dll unavailable");
        return false;
    }

    let proc = unsafe { GetProcAddress(user32, c"SetWindowCompositionAttribute".as_ptr()) };
    if proc.is_null() {
        tracing::warn!("accent acrylic skipped: SetWindowCompositionAttribute unavailable");
        return false;
    }
    let set_window_composition_attribute: SetWindowCompositionAttributeFn =
        unsafe { std::mem::transmute(proc) };

    let mut policy = AccentPolicy {
        accent_state,
        accent_flags: 0,
        gradient_color: gradient_abgr,
        animation_id: 0,
    };
    let mut data = WindowCompositionAttribData {
        attrib: WCA_ACCENT_POLICY,
        pv_data: &mut policy,
        cb_data: std::mem::size_of::<AccentPolicy>(),
    };
    let ok = unsafe { set_window_composition_attribute(hwnd, &mut data) };
    if ok == 0 {
        tracing::warn!("SetWindowCompositionAttribute failed for accent acrylic");
        false
    } else {
        true
    }
}

// ── Tier 4 / non-Windows: opaque no-op ───────────────────────────────────────

/// Performs no compositor work; the host paints the opaque fallback itself.
pub(crate) struct OpaqueBackend;

impl WindowBackdropBackend for OpaqueBackend {
    fn configure_attributes(&self, attrs: WindowAttributes) -> WindowAttributes {
        attrs
    }

    fn apply(&self, _window: &Window, _style: &WindowBackdropStyle) -> BackdropStatus {
        BackdropStatus {
            tier: BackdropTier::OpaqueFallback,
            backdrop_available: false,
        }
    }
}

#[cfg(test)]
mod opaque_backend_tests;

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    #[test]
    fn should_select_wasdk_backend_when_probe_succeeds() {
        for build in [1, 19_045, 22_621, 26_100, u32::MAX] {
            assert_eq!(
                selected_tier(build, true),
                BackdropTier::WasdkAcrylic,
                "build {build}"
            );
        }
    }

    #[test]
    fn should_restore_dwm_transient_acrylic_without_wasdk_on_windows_11() {
        for build in [22_621, 26_100, u32::MAX] {
            assert_eq!(
                selected_tier(build, false),
                BackdropTier::DwmTransientAcrylic,
                "build {build}"
            );
        }
    }

    #[test]
    fn should_select_accent_backend_without_wasdk_before_windows_11_22h2() {
        for build in [1, 19_045, 22_620] {
            assert_eq!(
                selected_tier(build, false),
                BackdropTier::AccentPolicyAcrylic,
                "build {build}"
            );
        }
    }
    #[test]
    fn should_select_opaque_backend_when_probe_fails_on_unknown_build() {
        assert_eq!(
            selected_tier(0, false),
            BackdropTier::OpaqueFallback,
            "unknown build without WASDK falls to opaque"
        );
    }

    #[test]
    fn should_enable_transparency_without_changing_chrome_when_acrylic_backend_is_selected() {
        for build in [1, 19_045, 22_620, 22_621, 26_100, u32::MAX] {
            for wasdk_ok in [false, true] {
                // Arrange
                let backend = select_backend(build, wasdk_ok);
                let attributes = Window::default_attributes()
                    .with_title("Harbor")
                    .with_theme(Some(winit::window::Theme::Dark))
                    .with_visible(false);

                // Act
                let configured = backend.configure_attributes(attributes);

                // Assert — both tiers need transparency, but startup stays hidden.
                assert!(configured.transparent, "build={build}, wasdk_ok={wasdk_ok}");
                assert!(!configured.visible);
                assert!(configured.decorations);
                assert_eq!(configured.title, "Harbor");
                assert_eq!(configured.preferred_theme, Some(winit::window::Theme::Dark));
            }
        }
    }

    #[test]
    fn should_pack_transparent_black_when_style_tint_is_zero() {
        // Arrange
        let style = WindowBackdropStyle {
            tint_rgb: [0.0, 0.0, 0.0],
            tint_opacity: 0.0,
            ..WindowBackdropStyle::default()
        };

        // Act
        let abgr = style_tint_abgr(&style);

        // Assert
        assert_eq!(abgr, 0x00_00_00_00);
    }

    #[test]
    fn should_clamp_alpha_to_zero_when_tint_opacity_is_negative() {
        // Arrange
        let style = WindowBackdropStyle {
            tint_rgb: [0.25, 0.5, 0.75],
            tint_opacity: -0.1,
            ..WindowBackdropStyle::default()
        };

        // Act
        let abgr = style_tint_abgr(&style);

        // Assert — alpha clamps independently; RGB is not premultiplied.
        assert_eq!(abgr, 0x00_BF_80_40);
    }

    #[test]
    fn should_pack_only_tint_when_fallback_and_luminosity_are_custom() {
        // Arrange
        let style = WindowBackdropStyle {
            fallback: [0.25, 0.5, 0.75],
            luminosity_opacity: 0.0,
            ..WindowBackdropStyle::default()
        };

        // Act
        let abgr = style_tint_abgr(&style);

        // Assert — non-tint style values must not leak into the AccentPolicy gradient.
        assert_eq!(abgr, 0x0F_FF_FF_FF);
    }

    #[test]
    fn should_pack_style_tint_into_abgr_for_accent_policy() {
        // White at 0.06 opacity → R=255 G=255 B=255 A=15
        let abgr = style_tint_abgr(&WindowBackdropStyle::default());
        assert_eq!(abgr, 0x0F_FF_FF_FF);
    }

    #[test]
    fn should_clamp_channels_when_packing_style_tint() {
        let style = WindowBackdropStyle {
            tint_rgb: [1.5, -0.1, 0.5],
            tint_opacity: 2.0,
            ..WindowBackdropStyle::default()
        };
        // Clamped to 255, 0, 128, 255
        assert_eq!(style_tint_abgr(&style), 0xFF_80_00_FF);
    }

    #[test]
    fn should_round_tint_channels_to_nearest_byte() {
        let style = WindowBackdropStyle {
            tint_rgb: [0.5, 0.5, 0.5],
            tint_opacity: 0.5,
            ..WindowBackdropStyle::default()
        };
        assert_eq!(style_tint_abgr(&style), 0x80_80_80_80);
    }

    #[test]
    fn should_pack_distinct_style_channels_in_abgr_order() {
        // Arrange — R=64, G=128, B=191, A=64.
        let style = WindowBackdropStyle {
            tint_rgb: [0.25, 0.5, 0.75],
            tint_opacity: 0.25,
            ..WindowBackdropStyle::default()
        };

        // Act
        let abgr = style_tint_abgr(&style);

        // Assert
        assert_eq!(abgr, 0x40_BF_80_40);
    }

    #[test]
    fn backdrop_style_follows_resolved_preset_and_opaque_fallback() {
        let dark = backdrop_style_for_appearance(ResolvedAppearance::default());
        assert_eq!(dark.fallback, WindowBackdropStyle::default().fallback);

        let light = backdrop_style_for_appearance(ResolvedAppearance {
            preset: ResolvedAppearancePreset::Light,
            ..Default::default()
        });
        assert!(light.fallback[0] > 0.9 && light.fallback[1] > 0.9 && light.fallback[2] > 0.9);

        let hc = backdrop_style_for_appearance(ResolvedAppearance {
            preset: ResolvedAppearancePreset::HighContrast,
            ..Default::default()
        });
        assert_eq!(hc.fallback, [0.0, 0.0, 0.0]);
        assert_eq!(hc.tint_opacity, 1.0);
    }

    #[test]
    fn should_reapply_window_theme_only_when_effective_theme_changes() {
        assert!(should_reapply_window_theme(None, Theme::Dark));
        assert!(should_reapply_window_theme(Some(Theme::Light), Theme::Dark));
        assert!(should_reapply_window_theme(Some(Theme::Dark), Theme::Light));
        assert!(!should_reapply_window_theme(Some(Theme::Dark), Theme::Dark));
        assert!(!should_reapply_window_theme(
            Some(Theme::Light),
            Theme::Light
        ));
    }

    #[test]
    fn dwm_attribute_constants_match_win32_values() {
        assert_eq!(DWMWA_USE_IMMERSIVE_DARK_MODE_PRE_20H1, 19);
        assert_eq!(DWMWA_USE_IMMERSIVE_DARK_MODE, 20);
        assert_eq!(DWMWA_CAPTION_COLOR, 35);
        assert_eq!(DWMWA_COLOR_NONE, 0xFFFF_FFFE);
        assert_eq!(DWMWA_SYSTEMBACKDROP_TYPE, 38);
        assert_eq!(DWMSBT_NONE, 1);
        assert_eq!(DWMSBT_TRANSIENTWINDOW, 3);
    }
}

#[cfg(all(test, not(target_os = "windows")))]
mod tests {
    use super::*;

    #[test]
    fn should_always_select_opaque_backend_outside_windows() {
        for build in [0, 19_045, 26_100] {
            for wasdk_ok in [false, true] {
                assert_eq!(
                    selected_tier(build, wasdk_ok),
                    BackdropTier::OpaqueFallback,
                    "build {build} wasdk_ok {wasdk_ok}"
                );
            }
        }
    }
}
