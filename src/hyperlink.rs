use anyhow::{Result, bail};

/// Applies Host URI policy before invoking the platform default handler.
pub(crate) fn open(uri: &str) -> Result<()> {
    dispatch(uri, platform_open)
}

fn dispatch(uri: &str, launcher: impl FnOnce(&str) -> Result<()>) -> Result<()> {
    if !allowed_scheme(uri) {
        bail!("hyperlink URI scheme is not allowed");
    }
    launcher(uri)
}

fn allowed_scheme(uri: &str) -> bool {
    if uri.is_empty()
        || uri.trim() != uri
        || uri.chars().any(char::is_control)
        || uri.starts_with("\\\\")
    {
        return false;
    }
    let Some((scheme, rest)) = uri.split_once(':') else {
        return false;
    };
    // Exact allowlist membership also guarantees valid ASCII scheme syntax.
    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
        let Some(after_slashes) = rest.strip_prefix("//") else {
            return false;
        };
        let authority = after_slashes
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default();
        return !authority.is_empty();
    }
    if scheme.eq_ignore_ascii_case("mailto") {
        return !rest.is_empty();
    }
    if scheme.eq_ignore_ascii_case("file") {
        return is_local_file_uri_rest(rest);
    }
    false
}

/// Allows only local `file:///...` and `file://localhost/...` URIs.
/// Rejects remote authorities, UNC paths, and leading backslash/percent-encoded escapes.
fn is_local_file_uri_rest(rest: &str) -> bool {
    let Some(after_slashes) = rest.strip_prefix("//") else {
        return false;
    };
    let Some(slash_idx) = after_slashes.find('/') else {
        return false;
    };
    let authority = &after_slashes[..slash_idx];
    if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
        return false;
    }
    let path = &after_slashes[slash_idx + 1..];
    if path.is_empty() {
        return false;
    }
    // Reject `file:////server/share`, `file:///\\server\share`, and `file:///%5c...`.
    if path.starts_with('/') || path.starts_with('\\') {
        return false;
    }
    if path.len() >= 3 && path[..3].eq_ignore_ascii_case("%5c") {
        return false;
    }
    true
}

#[cfg(target_os = "windows")]
fn platform_open(uri: &str) -> Result<()> {
    use anyhow::ensure;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::PCWSTR;

    let wide: Vec<u16> = uri.encode_utf16().chain(std::iter::once(0)).collect();
    let result = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            PCWSTR(wide.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    ensure!(
        result.0 as isize > 32,
        "default URI handler rejected the request"
    );
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn platform_open(_uri: &str) -> Result<()> {
    bail!("opening hyperlinks is unsupported on this platform")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn allowlist_is_ascii_case_insensitive_and_exact() {
        for uri in [
            "http://example.test",
            "HTTPS://example.test",
            "MailTo:user@example.test",
            "FILE:///C:/tmp/a.txt",
            "file://localhost/C:/tmp/a.txt",
            "file://LOCALHOST/C:/tmp/a.txt",
        ] {
            assert!(allowed_scheme(uri), "{uri}");
        }
        for uri in [
            "",
            "example.test",
            "javascript:alert(1)",
            "httpsx://example.test",
            "1http://example.test",
            "://example.test",
            "http+custom://example.test",
            " https://example.test",
            "https://example.test ",
            "https ://example.test",
            "https\t://example.test",
            "httр://example.test", // Cyrillic р is not ASCII p.
            "https\0://example.test",
            "http://",
            "https://",
            "https:///path-only",
            "mailto:",
            "file:C:/tmp/a.txt",
            "file://remotehost/share/a.txt",
            "file://remotehost",
            "file://C:/tmp/a.txt",
            "file:////server/share/a.txt",
            "file:///\\server\\share\\a.txt",
            "file:///%5c%5cserver/share/a.txt",
            "file:///%5C%5Cserver/share/a.txt",
            "file:/// ",
            "\\\\server\\share\\a.txt",
        ] {
            assert!(!allowed_scheme(uri), "{uri}");
        }
    }

    #[test]
    fn rejection_happens_before_launcher_and_launcher_errors_propagate() {
        let called = Cell::new(false);
        for blocked in [
            "custom:value",
            "file://remotehost/share/a.txt",
            "file:////server/share/a.txt",
            "\\\\server\\share\\a.txt",
        ] {
            assert!(
                dispatch(blocked, |_| {
                    called.set(true);
                    Ok(())
                })
                .is_err(),
                "{blocked}"
            );
            assert!(!called.get(), "{blocked}");
        }

        let error = dispatch("https://example.test", |_| bail!("launch failed"))
            .expect_err("launcher failure must be contained as an error");
        assert!(error.to_string().contains("launch failed"));
    }
}
