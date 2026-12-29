//! Shared native GPU resources and independent per-window surfaces.

use std::sync::Arc;

use anyhow::{Context as _, Result};
use winit::window::Window;

#[cfg(all(
    target_os = "windows",
    any(feature = "backend-dx12", feature = "wgpu-default")
))]
use windows::Win32::Foundation::HWND;
#[cfg(all(
    target_os = "windows",
    any(feature = "backend-dx12", feature = "wgpu-default")
))]
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
#[cfg(all(
    target_os = "windows",
    any(feature = "backend-dx12", feature = "wgpu-default")
))]
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIDevice,
    IDXGIFactory1,
};
#[cfg(all(
    target_os = "windows",
    any(feature = "backend-dx12", feature = "wgpu-default")
))]
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
#[cfg(all(
    target_os = "windows",
    any(feature = "backend-dx12", feature = "wgpu-default")
))]
use windows::core::Interface;
#[cfg(all(
    target_os = "windows",
    any(feature = "backend-dx12", feature = "wgpu-default")
))]
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

const DEFAULT_MAX_FRAME_LATENCY: u32 = 1;

fn select_present_mode(modes: &[wgpu::PresentMode]) -> wgpu::PresentMode {
    if modes.contains(&wgpu::PresentMode::Fifo) {
        wgpu::PresentMode::Fifo
    } else {
        modes.first().copied().unwrap_or(wgpu::PresentMode::Fifo)
    }
}

/// The desktop composition target layer for the renderer surface is always the upper slot
/// (ADR 0028). The application-owned backdrop occupies the lower slot.
#[cfg(target_os = "windows")]
pub const RENDER_TARGET_IS_TOPMOST: bool = true;

pub(super) fn selected_backends() -> wgpu::Backends {
    #[cfg(all(feature = "backend-dx12", feature = "backend-vulkan"))]
    {
        wgpu::Backends::DX12 | wgpu::Backends::VULKAN
    }
    #[cfg(all(feature = "backend-dx12", not(feature = "backend-vulkan")))]
    {
        wgpu::Backends::DX12
    }
    #[cfg(all(not(feature = "backend-dx12"), feature = "backend-vulkan"))]
    {
        wgpu::Backends::VULKAN
    }
    #[cfg(all(
        not(feature = "backend-dx12"),
        not(feature = "backend-vulkan"),
        target_os = "windows"
    ))]
    {
        // Desktop Acrylic requires a DirectComposition-capable swap chain.
        wgpu::Backends::DX12
    }
    #[cfg(all(
        not(feature = "backend-dx12"),
        not(feature = "backend-vulkan"),
        not(target_os = "windows")
    ))]
    {
        wgpu::Backends::all()
    }
}

/// Picks a compositing-capable alpha mode for the main window surface.
pub fn select_compositing_alpha_mode(
    modes: &[wgpu::CompositeAlphaMode],
) -> wgpu::CompositeAlphaMode {
    use wgpu::CompositeAlphaMode::{Auto, PostMultiplied, PreMultiplied};

    if modes.contains(&PreMultiplied) {
        return PreMultiplied;
    }
    if modes.contains(&PostMultiplied) {
        return PostMultiplied;
    }
    if modes.contains(&Auto) {
        return Auto;
    }
    modes.first().copied().unwrap_or(Auto)
}

/// Selects a surface alpha mode matching whether window translucency is active.
/// When `compositing` is false, prefers `Opaque` so the compositor can use MPO
/// direct scanout without blending against the desktop.
pub fn select_surface_alpha_mode(
    modes: &[wgpu::CompositeAlphaMode],
    compositing: bool,
) -> wgpu::CompositeAlphaMode {
    if compositing {
        select_compositing_alpha_mode(modes)
    } else if modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
        wgpu::CompositeAlphaMode::Opaque
    } else {
        modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Auto)
    }
}

#[cfg(all(
    target_os = "windows",
    any(feature = "backend-dx12", feature = "wgpu-default")
))]
struct CompositionHost {
    device: IDCompositionDevice,
    target: IDCompositionTarget,
    visual: IDCompositionVisual,
}

#[cfg(all(
    target_os = "windows",
    any(feature = "backend-dx12", feature = "wgpu-default")
))]
impl CompositionHost {
    fn commit(&self) {
        if let Err(error) = unsafe { self.device.Commit() } {
            tracing::warn!(?error, "failed to commit DirectComposition surface");
        }
    }

    fn create_replacement_surface(
        &self,
        instance: &wgpu::Instance,
    ) -> Result<(wgpu::Surface<'static>, IDCompositionVisual)> {
        let visual = unsafe {
            self.device
                .CreateVisual()
                .context("create replacement DirectComposition visual")?
        };
        let surface = unsafe {
            instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CompositionVisual(
                    visual.as_raw(),
                ))
                .context("create replacement DirectComposition surface")?
        };
        // Only rebind the root visual after surface creation succeeds so a
        // failure never orphans the live swapchain visual.
        unsafe {
            self.target
                .SetRoot(&visual)
                .context("rebind DirectComposition root visual")?;
        }
        Ok((surface, visual))
    }
}

#[cfg(all(
    target_os = "windows",
    any(feature = "backend-dx12", feature = "wgpu-default")
))]
fn create_main_surface(
    instance: &wgpu::Instance,
    window: &Arc<Window>,
    backends: wgpu::Backends,
) -> Result<(wgpu::Surface<'static>, Option<CompositionHost>)> {
    if !backends.contains(wgpu::Backends::DX12) {
        return Ok((
            instance
                .create_surface(Arc::clone(window))
                .context("create main surface")?,
            None,
        ));
    }

    let handle = window.window_handle().context("get Win32 window handle")?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        anyhow::bail!("main window is not a Win32 window");
    };

    let device: IDCompositionDevice = unsafe {
        DCompositionCreateDevice(None::<&IDXGIDevice>).context("create DirectComposition device")?
    };
    let target = unsafe {
        device
            .CreateTargetForHwnd(HWND(handle.hwnd.get() as *mut _), RENDER_TARGET_IS_TOPMOST)
            .context("create DirectComposition window target")?
    };
    let visual = unsafe {
        device
            .CreateVisual()
            .context("create DirectComposition visual")?
    };
    unsafe {
        target
            .SetRoot(&visual)
            .context("set DirectComposition root visual")?;
        device.Commit().context("commit DirectComposition tree")?;
    }
    let surface = unsafe {
        instance
            .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CompositionVisual(
                visual.as_raw(),
            ))
            .context("create DirectComposition surface")?
    };

    Ok((
        surface,
        Some(CompositionHost {
            device,
            target,
            visual,
        }),
    ))
}

/// Startup GPU adapter selection preference for a native window host.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum GpuPreference {
    /// Prefer the hardware GPU driving the window's monitor, with safe fallbacks.
    #[default]
    Auto,
    /// Prefer an integrated / low-power GPU.
    LowPower,
    /// Prefer a discrete / high-performance GPU.
    HighPerformance,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AdapterSelectionReason {
    DisplayAffinity,
    OverrideLowPower,
    OverrideHighPerformance,
    FallbackDefault,
    FallbackSoftware,
}

impl AdapterSelectionReason {
    const fn as_str(self) -> &'static str {
        match self {
            Self::DisplayAffinity => "display-affinity",
            Self::OverrideLowPower => "override-low-power",
            Self::OverrideHighPerformance => "override-high-performance",
            Self::FallbackDefault => "fallback-default",
            Self::FallbackSoftware => "fallback-software",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct DisplayAdapterId {
    vendor_id: u32,
    device_id: u32,
    description: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct AdapterCandidate {
    vendor_id: u32,
    device_id: u32,
    name: String,
    device_type: wgpu::DeviceType,
    surface_supported: bool,
}

fn match_display_owner_adapter(
    candidates: &[AdapterCandidate],
    owner: &DisplayAdapterId,
) -> Option<usize> {
    let mut first_id_match = None;
    for (idx, candidate) in candidates.iter().enumerate() {
        if !candidate.surface_supported || candidate.device_type == wgpu::DeviceType::Cpu {
            continue;
        }
        if candidate.vendor_id == owner.vendor_id && candidate.device_id == owner.device_id {
            if candidate.name == owner.description {
                return Some(idx);
            }
            first_id_match.get_or_insert(idx);
        }
    }
    first_id_match
}

#[cfg(all(
    target_os = "windows",
    any(feature = "backend-dx12", feature = "wgpu-default")
))]
fn decode_utf16_nul(wide: &[u16]) -> String {
    let len = wide.iter().position(|&ch| ch == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..len])
}

#[cfg(all(
    target_os = "windows",
    any(feature = "backend-dx12", feature = "wgpu-default")
))]
fn query_window_display_adapter(window: &Window) -> Option<DisplayAdapterId> {
    let handle = match window.window_handle() {
        Ok(handle) => handle,
        Err(error) => {
            tracing::debug!(?error, "failed to get window handle for display affinity");
            return None;
        }
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return None;
    };
    let hwnd = HWND(handle.hwnd.get() as *mut _);
    // SAFETY: `hwnd` is a live Win32 window handle borrowed from `window` for this call.
    let target_monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if target_monitor.is_invalid() {
        tracing::debug!("MonitorFromWindow returned an invalid HMONITOR");
        return None;
    }

    // SAFETY: `CreateDXGIFactory1` initializes and returns a COM `IDXGIFactory1` pointer.
    let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
        Ok(factory) => factory,
        Err(error) => {
            tracing::debug!(?error, "CreateDXGIFactory1 failed for display affinity");
            return None;
        }
    };

    let mut adapter_index = 0u32;
    loop {
        // SAFETY: `factory` is valid and `adapter_index` enumerates DXGI adapters sequentially.
        let adapter = match unsafe { factory.EnumAdapters1(adapter_index) } {
            Ok(adapter) => adapter,
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(error) => {
                tracing::debug!(
                    adapter_index,
                    ?error,
                    "DXGI EnumAdapters1 failed during display affinity lookup"
                );
                break;
            }
        };
        adapter_index += 1;

        // SAFETY: `adapter` is a valid `IDXGIAdapter1`.
        let desc = match unsafe { adapter.GetDesc1() } {
            Ok(desc) => desc,
            Err(error) => {
                tracing::debug!(?error, "DXGI adapter GetDesc1 failed");
                continue;
            }
        };
        if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
            continue;
        }

        let mut output_index = 0u32;
        loop {
            // SAFETY: `adapter` is valid and `output_index` enumerates outputs sequentially.
            let output = match unsafe { adapter.EnumOutputs(output_index) } {
                Ok(output) => output,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(error) => {
                    tracing::debug!(
                        output_index,
                        ?error,
                        "DXGI EnumOutputs failed during display affinity lookup"
                    );
                    break;
                }
            };
            output_index += 1;

            // SAFETY: `output` is a valid `IDXGIOutput`.
            let out_desc = match unsafe { output.GetDesc() } {
                Ok(out_desc) => out_desc,
                Err(error) => {
                    tracing::debug!(?error, "DXGI output GetDesc failed");
                    continue;
                }
            };
            if out_desc.Monitor == target_monitor {
                return Some(DisplayAdapterId {
                    vendor_id: desc.VendorId,
                    device_id: desc.DeviceId,
                    description: decode_utf16_nul(&desc.Description),
                });
            }
        }
    }

    None
}

async fn request_adapter_with_fallback(
    instance: &wgpu::Instance,
    surface: &wgpu::Surface<'_>,
    preferred: wgpu::PowerPreference,
    preferred_reason: AdapterSelectionReason,
) -> Result<(wgpu::Adapter, AdapterSelectionReason)> {
    let request = |power_preference, force_fallback_adapter| {
        instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference,
            compatible_surface: Some(surface),
            force_fallback_adapter,
            ..Default::default()
        })
    };

    if preferred != wgpu::PowerPreference::None {
        match request(preferred, false).await {
            Ok(adapter) => return Ok((adapter, preferred_reason)),
            Err(error) => {
                tracing::debug!(
                    ?preferred,
                    ?error,
                    "preferred GPU adapter request failed; falling back"
                );
            }
        }
    }

    match request(wgpu::PowerPreference::None, false).await {
        Ok(adapter) => Ok((adapter, AdapterSelectionReason::FallbackDefault)),
        Err(hardware_err) => {
            tracing::debug!(
                ?hardware_err,
                "default hardware adapter request failed; trying software fallback"
            );
            let adapter = request(wgpu::PowerPreference::None, true)
                .await
                .context("request adapter")?;
            Ok((adapter, AdapterSelectionReason::FallbackSoftware))
        }
    }
}

async fn select_adapter(
    instance: &wgpu::Instance,
    surface: &wgpu::Surface<'_>,
    main_window: &Window,
    backends: wgpu::Backends,
    preference: GpuPreference,
) -> Result<(wgpu::Adapter, AdapterSelectionReason)> {
    match preference {
        GpuPreference::Auto => {
            #[cfg(all(
                target_os = "windows",
                any(feature = "backend-dx12", feature = "wgpu-default")
            ))]
            if backends.contains(wgpu::Backends::DX12)
                && let Some(owner) = query_window_display_adapter(main_window)
            {
                let adapters = instance.enumerate_adapters(backends).await;
                let candidates: Vec<AdapterCandidate> = adapters
                    .iter()
                    .map(|adapter| {
                        let info = adapter.get_info();
                        AdapterCandidate {
                            vendor_id: info.vendor,
                            device_id: info.device,
                            name: info.name,
                            device_type: info.device_type,
                            surface_supported: adapter.is_surface_supported(surface),
                        }
                    })
                    .collect();
                if let Some(idx) = match_display_owner_adapter(&candidates, &owner) {
                    let adapter = adapters
                        .into_iter()
                        .nth(idx)
                        .expect("matched adapter index must be in bounds");
                    return Ok((adapter, AdapterSelectionReason::DisplayAffinity));
                }
                tracing::debug!(
                    vendor_id = owner.vendor_id,
                    device_id = owner.device_id,
                    description = %owner.description,
                    "display-owning DXGI adapter had no compatible wgpu match; falling back"
                );
            }
            #[cfg(not(all(
                target_os = "windows",
                any(feature = "backend-dx12", feature = "wgpu-default")
            )))]
            let _ = (main_window, backends);

            request_adapter_with_fallback(
                instance,
                surface,
                wgpu::PowerPreference::None,
                AdapterSelectionReason::FallbackDefault,
            )
            .await
        }
        GpuPreference::LowPower => {
            request_adapter_with_fallback(
                instance,
                surface,
                wgpu::PowerPreference::LowPower,
                AdapterSelectionReason::OverrideLowPower,
            )
            .await
        }
        GpuPreference::HighPerformance => {
            request_adapter_with_fallback(
                instance,
                surface,
                wgpu::PowerPreference::HighPerformance,
                AdapterSelectionReason::OverrideHighPerformance,
            )
            .await
        }
    }
}

/// Reusable native GPU resources shared by all window surfaces.
pub struct SharedGpu {
    monitor: super::gpu_fault::GpuMonitor,
    instance: Arc<wgpu::Instance>,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl SharedGpu {
    /// Bootstraps the shared adapter from the main window's compatible surface.
    pub(crate) async fn new(
        main_window: Arc<Window>,
        wake: super::GpuWake,
        preference: GpuPreference,
    ) -> Result<(Self, WindowSurface)> {
        let size = main_window.inner_size();
        let backends = selected_backends();
        let instance = Arc::new(wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        }));

        #[cfg(all(
            target_os = "windows",
            any(feature = "backend-dx12", feature = "wgpu-default")
        ))]
        let (surface, composition_host) = create_main_surface(&instance, &main_window, backends)?;
        #[cfg(not(all(
            target_os = "windows",
            any(feature = "backend-dx12", feature = "wgpu-default")
        )))]
        let surface = instance
            .create_surface(Arc::clone(&main_window))
            .context("create main surface")?;

        let (adapter, selection_reason) =
            select_adapter(&instance, &surface, &main_window, backends, preference).await?;
        let info = adapter.get_info();
        tracing::info!(
            name = %info.name,
            backend = ?info.backend,
            device_type = ?info.device_type,
            ?preference,
            selection_reason = selection_reason.as_str(),
            "selected gpu adapter"
        );
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: None,
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
            })
            .await
            .context("request device")?;

        let monitor = super::gpu_fault::GpuMonitor::start(&device, wake)
            .context("start GPU notification progress")?;
        let gpu = Self {
            monitor,
            instance,
            adapter,
            device,
            queue,
        };
        let main_surface = WindowSurface::from_surface(
            surface,
            #[cfg(all(
                target_os = "windows",
                any(feature = "backend-dx12", feature = "wgpu-default")
            ))]
            composition_host,
            &gpu,
            (size.width, size.height),
            true,
        )?;
        Ok((gpu, main_surface))
    }

    /// Creates and configures an independent secondary surface against this adapter.
    pub(crate) fn create_window_surface(&self, window: Arc<Window>) -> Result<WindowSurface> {
        let size = window.inner_size();
        let surface = self
            .instance
            .create_surface(Arc::clone(&window))
            .with_context(|| format!("create surface for window {:?}", window.id()))?;
        WindowSurface::from_surface(
            surface,
            #[cfg(all(
                target_os = "windows",
                any(feature = "backend-dx12", feature = "wgpu-default")
            ))]
            None,
            self,
            (size.width, size.height),
            false,
        )
    }

    /// Persistent observation; never consumes or resets the shared failure.
    pub fn fault(&self) -> Option<super::GpuFault> {
        self.monitor.fault()
    }

    /// Borrowed device access. Do not replace the Host's error/lost callbacks.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Returns read-only metadata for the initialized GPU adapter.
    pub fn adapter_info(&self) -> wgpu::AdapterInfo {
        self.adapter.get_info()
    }
}

#[cfg(all(
    target_os = "windows",
    any(feature = "backend-dx12", feature = "wgpu-default")
))]
fn dcomp_commit_needed(committed: &mut bool, recovery: bool) -> bool {
    if recovery || !*committed {
        *committed = true;
        true
    } else {
        false
    }
}

/// One window's presentation surface and nonzero configuration.
///
/// `surface` is declared before the Windows composition keepalive so the surface is destroyed
/// first, while the visual tree it targets is still alive.
pub(crate) struct WindowSurface {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    alpha_modes: Vec<wgpu::CompositeAlphaMode>,
    #[cfg(all(
        target_os = "windows",
        any(feature = "backend-dx12", feature = "wgpu-default")
    ))]
    composition_host: Option<CompositionHost>,
    #[cfg(all(
        target_os = "windows",
        any(feature = "backend-dx12", feature = "wgpu-default")
    ))]
    swapchain_committed: bool,
}

impl WindowSurface {
    fn from_surface(
        surface: wgpu::Surface<'static>,
        #[cfg(all(
            target_os = "windows",
            any(feature = "backend-dx12", feature = "wgpu-default")
        ))]
        composition_host: Option<CompositionHost>,
        gpu: &SharedGpu,
        size: (u32, u32),
        compositing: bool,
    ) -> Result<Self> {
        let capabilities = surface.get_capabilities(&gpu.adapter);
        let format = capabilities
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .or_else(|| capabilities.formats.first().copied())
            .context("surface reports no supported texture formats")?;
        let alpha_modes = capabilities.alpha_modes;
        let alpha_mode = if compositing {
            select_surface_alpha_mode(&alpha_modes, true)
        } else {
            alpha_modes
                .first()
                .copied()
                .context("surface reports no supported alpha modes")?
        };
        let mut usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        if capabilities.usages.contains(wgpu::TextureUsages::COPY_SRC) {
            usage |= wgpu::TextureUsages::COPY_SRC;
        }
        let config = wgpu::SurfaceConfiguration {
            usage,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size.0.max(1),
            height: size.1.max(1),
            present_mode: select_present_mode(&capabilities.present_modes),
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: DEFAULT_MAX_FRAME_LATENCY,
        };
        #[cfg(all(
            target_os = "windows",
            any(feature = "backend-dx12", feature = "wgpu-default")
        ))]
        let mut swapchain_committed = false;
        if size.0 > 0 && size.1 > 0 {
            surface.configure(gpu.device(), &config);
            #[cfg(all(
                target_os = "windows",
                any(feature = "backend-dx12", feature = "wgpu-default")
            ))]
            if let Some(host) = composition_host.as_ref() {
                host.commit();
                swapchain_committed = true;
            }
        }
        Ok(Self {
            surface,
            config,
            alpha_modes,
            #[cfg(all(
                target_os = "windows",
                any(feature = "backend-dx12", feature = "wgpu-default")
            ))]
            composition_host,
            #[cfg(all(
                target_os = "windows",
                any(feature = "backend-dx12", feature = "wgpu-default")
            ))]
            swapchain_committed,
        })
    }

    /// Reconfigures this surface only for drawable dimensions.
    ///
    /// Steady-state `ResizeBuffers` preserves an already-committed DirectComposition
    /// visual, so `DComp::Commit()` is only required when configuring from a 0×0
    /// initial start or after swapchain loss/recreation.
    pub fn configure_size(&mut self, gpu: &SharedGpu, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(gpu.device(), &self.config);
        #[cfg(all(
            target_os = "windows",
            any(feature = "backend-dx12", feature = "wgpu-default")
        ))]
        if dcomp_commit_needed(&mut self.swapchain_committed, false)
            && let Some(host) = self.composition_host.as_ref()
        {
            host.commit();
        }
    }

    /// Reconfigures this surface after `SurfaceError::Lost`/`Outdated`, ensuring
    /// DirectComposition re-commits if `configure` recreated the swapchain.
    pub fn reconfigure_after_loss(&mut self, gpu: &SharedGpu, width: u32, height: u32) {
        #[cfg(all(
            target_os = "windows",
            any(feature = "backend-dx12", feature = "wgpu-default")
        ))]
        {
            self.swapchain_committed = false;
        }
        self.configure_size(gpu, width, height);
    }

    /// Switches surface alpha mode between transparent compositing and opaque scanout
    /// when supported by the swapchain capabilities.
    ///
    /// On Windows DX12, `DXGI_ALPHA_MODE` is immutable on an existing swapchain
    /// (`ResizeBuffers` ignores `alpha_mode`), so switching modes replaces the
    /// swapchain via a fresh `IDCompositionVisual` bound to the existing target
    /// (preserving ADR 0028 dual-composition Z-order).
    pub fn set_compositing(
        &mut self,
        gpu: &SharedGpu,
        compositing: bool,
    ) -> wgpu::CompositeAlphaMode {
        let target = select_surface_alpha_mode(&self.alpha_modes, compositing);
        if target != self.config.alpha_mode {
            let mut next_config = self.config.clone();
            next_config.alpha_mode = target;
            if next_config.width > 0 && next_config.height > 0 {
                #[cfg(all(
                    target_os = "windows",
                    any(feature = "backend-dx12", feature = "wgpu-default")
                ))]
                if let Some(host) = self.composition_host.as_mut() {
                    return match host.create_replacement_surface(&gpu.instance) {
                        Ok((new_surface, new_visual)) => {
                            let old_visual = std::mem::replace(&mut host.visual, new_visual);
                            self.surface = new_surface;
                            drop(old_visual);
                            self.config = next_config;
                            self.surface.configure(gpu.device(), &self.config);
                            host.commit();
                            self.swapchain_committed = true;
                            self.config.alpha_mode
                        }
                        Err(error) => {
                            tracing::warn!(
                                %error,
                                ?target,
                                "failed to recreate swapchain for alpha mode change"
                            );
                            // Keep the existing visual, surface, and alpha_mode intact
                            // because DX12 ResizeBuffers ignores alpha_mode changes.
                            self.config.alpha_mode
                        }
                    };
                }
                self.config = next_config;
                self.surface.configure(gpu.device(), &self.config);
                #[cfg(all(
                    target_os = "windows",
                    any(feature = "backend-dx12", feature = "wgpu-default")
                ))]
                if let Some(host) = self.composition_host.as_ref() {
                    host.commit();
                    self.swapchain_committed = true;
                }
            } else {
                self.config = next_config;
            }
        }
        self.config.alpha_mode
    }

    pub fn surface(&self) -> &wgpu::Surface<'static> {
        &self.surface
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    pub fn alpha_mode(&self) -> wgpu::CompositeAlphaMode {
        self.config.alpha_mode
    }

    pub fn supports_copy_src(&self) -> bool {
        self.config.usage.contains(wgpu::TextureUsages::COPY_SRC)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::CompositeAlphaMode::{Auto, Opaque, PostMultiplied, PreMultiplied};

    #[test]
    fn compositing_alpha_mode_prefers_transparency() {
        assert_eq!(
            select_compositing_alpha_mode(&[Opaque, Auto, PostMultiplied, PreMultiplied]),
            PreMultiplied
        );
        assert_eq!(
            select_compositing_alpha_mode(&[Opaque, Auto, PostMultiplied]),
            PostMultiplied
        );
        assert_eq!(select_compositing_alpha_mode(&[Opaque, Auto]), Auto);
        assert_eq!(select_compositing_alpha_mode(&[Opaque]), Opaque);
        assert_eq!(select_compositing_alpha_mode(&[]), Auto);
    }

    #[test]
    fn surface_alpha_mode_switches_between_compositing_and_opaque() {
        let both = [PreMultiplied, Opaque, PostMultiplied];
        assert_eq!(select_surface_alpha_mode(&both, true), PreMultiplied);
        assert_eq!(select_surface_alpha_mode(&both, false), Opaque);
        assert_eq!(
            select_surface_alpha_mode(&[PreMultiplied], false),
            PreMultiplied
        );
        assert_eq!(select_surface_alpha_mode(&[Opaque], true), Opaque);
        assert_eq!(select_surface_alpha_mode(&[], false), Auto);
    }

    #[test]
    fn present_mode_prefers_fifo_for_low_latency_vsync_pacing() {
        assert_eq!(
            select_present_mode(&[wgpu::PresentMode::Mailbox, wgpu::PresentMode::Fifo]),
            wgpu::PresentMode::Fifo
        );
        assert_eq!(
            select_present_mode(&[wgpu::PresentMode::Mailbox, wgpu::PresentMode::Immediate]),
            wgpu::PresentMode::Mailbox
        );
        assert_eq!(
            select_present_mode(&[wgpu::PresentMode::Fifo, wgpu::PresentMode::Immediate]),
            wgpu::PresentMode::Fifo
        );
        assert_eq!(select_present_mode(&[]), wgpu::PresentMode::Fifo);
        assert_eq!(DEFAULT_MAX_FRAME_LATENCY, 1);
    }

    #[cfg(all(
        target_os = "windows",
        not(feature = "backend-dx12"),
        not(feature = "backend-vulkan")
    ))]
    #[test]
    fn windows_defaults_to_dx12() {
        assert_eq!(selected_backends(), wgpu::Backends::DX12);
    }

    fn candidate(
        vendor_id: u32,
        device_id: u32,
        name: &str,
        device_type: wgpu::DeviceType,
        surface_supported: bool,
    ) -> AdapterCandidate {
        AdapterCandidate {
            vendor_id,
            device_id,
            name: name.to_owned(),
            device_type,
            surface_supported,
        }
    }

    #[test]
    fn display_affinity_picks_igpu_or_dgpu_matching_display_owner() {
        let candidates = vec![
            candidate(
                0x8086,
                0xA7A0,
                "Intel(R) Iris(R) Xe Graphics",
                wgpu::DeviceType::IntegratedGpu,
                true,
            ),
            candidate(
                0x10DE,
                0x28E0,
                "NVIDIA GeForce RTX 4060 Laptop GPU",
                wgpu::DeviceType::DiscreteGpu,
                true,
            ),
            candidate(
                0x1414,
                0x008C,
                "Microsoft Basic Render Driver",
                wgpu::DeviceType::Cpu,
                true,
            ),
        ];

        let igpu_owner = DisplayAdapterId {
            vendor_id: 0x8086,
            device_id: 0xA7A0,
            description: "Intel(R) Iris(R) Xe Graphics".to_owned(),
        };
        assert_eq!(
            match_display_owner_adapter(&candidates, &igpu_owner),
            Some(0)
        );

        let dgpu_owner = DisplayAdapterId {
            vendor_id: 0x10DE,
            device_id: 0x28E0,
            description: "NVIDIA GeForce RTX 4060 Laptop GPU".to_owned(),
        };
        assert_eq!(
            match_display_owner_adapter(&candidates, &dgpu_owner),
            Some(1)
        );
    }

    #[test]
    fn display_affinity_skips_cpu_and_incompatible_candidates_and_tiebreaks_by_name() {
        let candidates = vec![
            candidate(
                0x10DE,
                0x28E0,
                "NVIDIA GeForce RTX 4060 Laptop GPU",
                wgpu::DeviceType::Cpu,
                true,
            ),
            candidate(
                0x10DE,
                0x28E0,
                "NVIDIA GeForce RTX 4060 Laptop GPU (Incompatible)",
                wgpu::DeviceType::DiscreteGpu,
                false,
            ),
            candidate(
                0x10DE,
                0x28E0,
                "NVIDIA GeForce RTX 4060 Laptop GPU #1",
                wgpu::DeviceType::DiscreteGpu,
                true,
            ),
            candidate(
                0x10DE,
                0x28E0,
                "NVIDIA GeForce RTX 4060 Laptop GPU #2",
                wgpu::DeviceType::DiscreteGpu,
                true,
            ),
        ];

        let owner_second = DisplayAdapterId {
            vendor_id: 0x10DE,
            device_id: 0x28E0,
            description: "NVIDIA GeForce RTX 4060 Laptop GPU #2".to_owned(),
        };
        assert_eq!(
            match_display_owner_adapter(&candidates, &owner_second),
            Some(3)
        );

        let owner_different_name = DisplayAdapterId {
            vendor_id: 0x10DE,
            device_id: 0x28E0,
            description: "NVIDIA RTX".to_owned(),
        };
        assert_eq!(
            match_display_owner_adapter(&candidates, &owner_different_name),
            Some(2)
        );

        let missing_owner = DisplayAdapterId {
            vendor_id: 0x1002,
            device_id: 0x1234,
            description: "AMD Radeon".to_owned(),
        };
        assert_eq!(
            match_display_owner_adapter(&candidates, &missing_owner),
            None
        );
    }

    #[cfg(all(
        target_os = "windows",
        any(feature = "backend-dx12", feature = "wgpu-default")
    ))]
    #[test]
    fn utf16_nul_decoder_truncates_at_first_nul() {
        let wide = [b'G' as u16, b'P' as u16, b'U' as u16, 0, b'X' as u16];
        assert_eq!(decode_utf16_nul(&wide), "GPU");
    }

    #[cfg(all(
        target_os = "windows",
        any(feature = "backend-dx12", feature = "wgpu-default")
    ))]
    #[test]
    fn dcomp_commit_policy_commits_after_zero_start_and_loss_recovery_only() {
        // 0x0 start begins uncommitted; first non-zero configure commits once.
        let mut committed = false;
        assert!(dcomp_commit_needed(&mut committed, false));
        assert!(committed);
        // Steady-state resize skips commit.
        assert!(!dcomp_commit_needed(&mut committed, false));
        assert!(committed);
        // Loss recovery resets and commits again.
        assert!(dcomp_commit_needed(&mut committed, true));
        assert!(committed);
        assert!(!dcomp_commit_needed(&mut committed, false));
    }
}
