//! Runtime installation layout detection (Portable ZIP vs. per-user/per-machine MSI vs. dev).

use std::path::Path;

use harbor_config::portable_dir_for;

use crate::updater::core::{InstallKind, MsiScope};

/// Matches `UpgradeCode` in `installer/windows/Harbor.wxs`.
pub const HARBOR_UPGRADE_CODE: &str = "{8D8528C4-4752-4A7C-9AC4-15794BE37D83}";

/// Detects whether `exe_path` is running as a Portable ZIP, an MSI installation, or a dev binary.
pub fn detect_install_kind(exe_path: &Path) -> InstallKind {
    if let Some(root_dir) = portable_dir_for(Some(exe_path)) {
        return InstallKind::Portable {
            root_dir: root_dir.to_path_buf(),
        };
    }

    #[cfg(windows)]
    if let Some(msi) = detect_windows_msi(exe_path) {
        return msi;
    }

    let exe_dir = exe_path.parent().map(Path::to_path_buf).unwrap_or_default();
    InstallKind::UnpackagedDev { exe_dir }
}

#[cfg(windows)]
fn detect_windows_msi(exe_path: &Path) -> Option<InstallKind> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, RegCloseKey,
        RegOpenKeyExW, RegQueryValueExW,
    };
    use windows::core::PCWSTR;

    fn registry_has_harbor_install(root: HKEY) -> bool {
        let subkey: Vec<u16> = "Software\\Harbor\\Installations"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let value_name: Vec<u16> = "Installed"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut hkey = HKEY::default();
        // SAFETY: Standard Win32 registry existence check with KEY_WOW64_64KEY.
        let opened = unsafe {
            RegOpenKeyExW(
                root,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                KEY_READ | KEY_WOW64_64KEY,
                &mut hkey,
            )
        };
        if opened.is_err() {
            return false;
        }
        let mut data_len = 0u32;
        let queried = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(value_name.as_ptr()),
                None,
                None,
                None,
                Some(&mut data_len),
            )
        };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        queried.is_ok() && data_len > 0
    }

    fn find_related_product_code() -> Option<String> {
        #[link(name = "msi")]
        unsafe extern "system" {
            fn MsiEnumRelatedProductsW(
                upgrade_code: *const u16,
                reserved: u32,
                index: u32,
                product_buf: *mut u16,
            ) -> u32;
        }
        let upgrade: Vec<u16> = HARBOR_UPGRADE_CODE
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut buf = [0u16; 39];
        // SAFETY: `buf` holds 39 UTF-16 code units as required by MsiEnumRelatedProductsW.
        let status = unsafe { MsiEnumRelatedProductsW(upgrade.as_ptr(), 0, 0, buf.as_mut_ptr()) };
        if status != 0 {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let code = String::from_utf16_lossy(&buf[..len]);
        (!code.is_empty()).then_some(code)
    }

    let install_dir = exe_path.parent()?.to_path_buf();
    let user_installed = registry_has_harbor_install(HKEY_CURRENT_USER);
    let machine_installed = registry_has_harbor_install(HKEY_LOCAL_MACHINE);
    let exe_str = exe_path.to_string_lossy().to_ascii_lowercase();

    // Only classify as MSI when running from an installed directory (not `target/debug` or `target/release`).
    if exe_str.contains("\\target\\") {
        return None;
    }

    let scope = if user_installed && !machine_installed {
        MsiScope::PerUser
    } else if machine_installed && !user_installed {
        MsiScope::PerMachine
    } else if machine_installed && user_installed {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA")
            && exe_str.starts_with(&local_app_data.to_ascii_lowercase())
        {
            MsiScope::PerUser
        } else {
            MsiScope::PerMachine
        }
    } else {
        return None;
    };

    Some(InstallKind::Msi {
        scope,
        install_dir,
        product_code: find_related_product_code(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_install_kind_prefers_portable_marker() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("harbor-server.exe");
        std::fs::write(&exe, b"").unwrap();
        std::fs::write(dir.path().join("harbor.portable"), b"").unwrap();
        assert_eq!(
            detect_install_kind(&exe),
            InstallKind::Portable {
                root_dir: dir.path().to_path_buf(),
            }
        );
    }
}
