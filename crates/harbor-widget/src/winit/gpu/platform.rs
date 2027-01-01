//! Platform-specific swapchain composition and display-affinity adapter lookup.

use std::sync::Arc;

use anyhow::{Context as _, Result};
use winit::window::Window;

use super::DisplayAdapterId;

#[cfg(all(
    target_os = "windows",
    any(feature = "backend-dx12", feature = "wgpu-default")
))]
mod imp {
    use super::*;
    use crate::winit::gpu::RENDER_TARGET_IS_TOPMOST;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::DirectComposition::{
        DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIDevice,
        IDXGIFactory1,
    };
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
    use windows::core::Interface;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    struct CompositionHost {
        device: IDCompositionDevice,
        target: IDCompositionTarget,
        visual: IDCompositionVisual,
    }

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

    pub(in crate::winit::gpu) struct PlatformComposition {
        host: Option<CompositionHost>,
        swapchain_committed: bool,
    }

    impl PlatformComposition {
        pub(in crate::winit::gpu) fn none() -> Self {
            Self {
                host: None,
                swapchain_committed: false,
            }
        }

        pub(in crate::winit::gpu) fn create_main_surface(
            instance: &wgpu::Instance,
            window: &Arc<Window>,
            backends: wgpu::Backends,
        ) -> Result<(wgpu::Surface<'static>, Self)> {
            if !backends.contains(wgpu::Backends::DX12) {
                return Ok((
                    instance
                        .create_surface(Arc::clone(window))
                        .context("create main surface")?,
                    Self::none(),
                ));
            }

            let handle = window.window_handle().context("get Win32 window handle")?;
            let RawWindowHandle::Win32(handle) = handle.as_raw() else {
                anyhow::bail!("main window is not a Win32 window");
            };

            let device: IDCompositionDevice = unsafe {
                DCompositionCreateDevice(None::<&IDXGIDevice>)
                    .context("create DirectComposition device")?
            };
            let target = unsafe {
                device
                    .CreateTargetForHwnd(
                        HWND(handle.hwnd.get() as *mut _),
                        RENDER_TARGET_IS_TOPMOST,
                    )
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
                Self {
                    host: Some(CompositionHost {
                        device,
                        target,
                        visual,
                    }),
                    swapchain_committed: false,
                },
            ))
        }

        pub(in crate::winit::gpu) fn commit_initial(&mut self) {
            if let Some(host) = self.host.as_ref() {
                host.commit();
                self.swapchain_committed = true;
            }
        }

        pub(in crate::winit::gpu) fn commit_after_configure(&mut self) {
            if dcomp_commit_needed(&mut self.swapchain_committed, false)
                && let Some(host) = self.host.as_ref()
            {
                host.commit();
            }
        }

        pub(in crate::winit::gpu) fn reset_commit(&mut self) {
            self.swapchain_committed = false;
        }

        /// Replaces the swapchain surface for alpha mode changes on DX12 where
        /// `ResizeBuffers` ignores `alpha_mode`. Returns `Some(true)` on success,
        /// `Some(false)` on failure (caller must keep existing surface/mode), or
        /// `None` when no DirectComposition host is attached.
        pub(in crate::winit::gpu) fn reconfigure_alpha_mode(
            &mut self,
            instance: &wgpu::Instance,
            device: &wgpu::Device,
            surface: &mut wgpu::Surface<'static>,
            config: &mut wgpu::SurfaceConfiguration,
            next_config: wgpu::SurfaceConfiguration,
        ) -> Option<bool> {
            let host = self.host.as_mut()?;
            match host.create_replacement_surface(instance) {
                Ok((new_surface, new_visual)) => {
                    let old_visual = std::mem::replace(&mut host.visual, new_visual);
                    *surface = new_surface;
                    drop(old_visual);
                    *config = next_config;
                    surface.configure(device, config);
                    host.commit();
                    self.swapchain_committed = true;
                    Some(true)
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        target = ?next_config.alpha_mode,
                        "failed to recreate swapchain for alpha mode change"
                    );
                    Some(false)
                }
            }
        }
    }

    fn dcomp_commit_needed(committed: &mut bool, recovery: bool) -> bool {
        if recovery || !*committed {
            *committed = true;
            true
        } else {
            false
        }
    }

    fn decode_utf16_nul(wide: &[u16]) -> String {
        let len = wide.iter().position(|&ch| ch == 0).unwrap_or(wide.len());
        String::from_utf16_lossy(&wide[..len])
    }

    pub(in crate::winit::gpu) fn query_window_display_adapter(
        window: &Window,
        backends: wgpu::Backends,
    ) -> Option<DisplayAdapterId> {
        if !backends.contains(wgpu::Backends::DX12) {
            return None;
        }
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

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn utf16_nul_decoder_truncates_at_first_nul() {
            let wide = [b'G' as u16, b'P' as u16, b'U' as u16, 0, b'X' as u16];
            assert_eq!(decode_utf16_nul(&wide), "GPU");
        }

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
}

#[cfg(not(all(
    target_os = "windows",
    any(feature = "backend-dx12", feature = "wgpu-default")
)))]
mod imp {
    use super::*;

    pub(in crate::winit::gpu) struct PlatformComposition;

    impl PlatformComposition {
        pub(in crate::winit::gpu) fn none() -> Self {
            Self
        }

        pub(in crate::winit::gpu) fn create_main_surface(
            instance: &wgpu::Instance,
            window: &Arc<Window>,
            _backends: wgpu::Backends,
        ) -> Result<(wgpu::Surface<'static>, Self)> {
            Ok((
                instance
                    .create_surface(Arc::clone(window))
                    .context("create main surface")?,
                Self,
            ))
        }

        pub(in crate::winit::gpu) fn commit_initial(&mut self) {}
        pub(in crate::winit::gpu) fn commit_after_configure(&mut self) {}
        pub(in crate::winit::gpu) fn reset_commit(&mut self) {}

        pub(in crate::winit::gpu) fn reconfigure_alpha_mode(
            &mut self,
            _instance: &wgpu::Instance,
            _device: &wgpu::Device,
            _surface: &mut wgpu::Surface<'static>,
            _config: &mut wgpu::SurfaceConfiguration,
            _next_config: wgpu::SurfaceConfiguration,
        ) -> Option<bool> {
            None
        }
    }

    pub(in crate::winit::gpu) fn query_window_display_adapter(
        _window: &Window,
        _backends: wgpu::Backends,
    ) -> Option<DisplayAdapterId> {
        None
    }
}

pub(super) use imp::{PlatformComposition, query_window_display_adapter};
