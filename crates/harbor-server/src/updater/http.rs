//! Windows WinHTTP client for HTTPS manifest fetches and staged package downloads.

use std::fs::{self, File};
use std::io::Write as _;
use std::path::Path;

use crate::updater::core::validate_download_url;

#[cfg(windows)]
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_REFRESH, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};
#[cfg(windows)]
use windows::core::PCWSTR;

const CONNECT_TIMEOUT_MS: i32 = 10_000;
const SEND_TIMEOUT_MS: i32 = 15_000;
const RECEIVE_TIMEOUT_MS: i32 = 30_000;

/// Parsed HTTP/HTTPS URL parts sufficient for WinHTTP requests.
#[derive(Debug, Eq, PartialEq)]
struct ParsedUrl {
    https: bool,
    host: String,
    port: u16,
    path_and_query: String,
}

fn parse_url(url: &str, allow_loopback_http: bool) -> Result<ParsedUrl, String> {
    validate_download_url(url, allow_loopback_http)?;
    let (https, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(format!("unsupported URL scheme: '{url}'"));
    };

    let (authority, path_and_query) = match rest.find(['/', '?']) {
        Some(idx) => {
            let path = &rest[idx..];
            let path = if path.starts_with('?') {
                format!("/{path}")
            } else {
                path.to_owned()
            };
            (&rest[..idx], path)
        }
        None => (rest, "/".to_owned()),
    };

    if authority.is_empty() {
        return Err(format!("missing host in URL: '{url}'"));
    }

    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        let port = p
            .parse::<u16>()
            .map_err(|_| format!("invalid port in URL: '{url}'"))?;
        (h.to_owned(), port)
    } else {
        (authority.to_owned(), if https { 443 } else { 80 })
    };

    if host.is_empty() {
        return Err(format!("missing host in URL: '{url}'"));
    }

    Ok(ParsedUrl {
        https,
        host,
        port,
        path_and_query,
    })
}

#[cfg(windows)]
struct WinHttpHandle(*mut std::ffi::c_void);

#[cfg(windows)]
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Handle was returned by a WinHttp* constructor and is closed exactly once.
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn perform_get(
    url: &str,
    allow_loopback_http: bool,
    mut on_chunk: impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    let parsed = parse_url(url, allow_loopback_http)?;
    let user_agent = to_wide_null(&format!("Harbor/{}", env!("CARGO_PKG_VERSION")));
    let host = to_wide_null(&parsed.host);
    let verb = to_wide_null("GET");
    let path = to_wide_null(&parsed.path_and_query);

    // SAFETY: Standard WinHTTP synchronous GET sequence with RAII handles.
    let session = unsafe {
        WinHttpOpen(
            PCWSTR(user_agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    };
    if session.is_null() {
        return Err(format!(
            "WinHttpOpen failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let session = WinHttpHandle(session);

    unsafe {
        let _ = WinHttpSetTimeouts(
            session.0,
            CONNECT_TIMEOUT_MS,
            CONNECT_TIMEOUT_MS,
            SEND_TIMEOUT_MS,
            RECEIVE_TIMEOUT_MS,
        );
    }

    let connect = unsafe { WinHttpConnect(session.0, PCWSTR(host.as_ptr()), parsed.port, 0) };
    if connect.is_null() {
        return Err(format!(
            "WinHttpConnect failed for '{}': {}",
            parsed.host,
            std::io::Error::last_os_error()
        ));
    }
    let connect = WinHttpHandle(connect);

    let flags = WINHTTP_FLAG_REFRESH
        | if parsed.https {
            WINHTTP_FLAG_SECURE
        } else {
            windows::Win32::Networking::WinHttp::WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
    let request = unsafe {
        WinHttpOpenRequest(
            connect.0,
            PCWSTR(verb.as_ptr()),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        )
    };
    if request.is_null() {
        return Err(format!(
            "WinHttpOpenRequest failed for '{url}': {}",
            std::io::Error::last_os_error()
        ));
    }
    let request = WinHttpHandle(request);

    unsafe {
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)
            .map_err(|err| format!("WinHttpSendRequest failed for '{url}': {err}"))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(|err| format!("WinHttpReceiveResponse failed for '{url}': {err}"))?;
    }

    let mut status_code: u32 = 0;
    let mut status_len = std::mem::size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status_code as *mut u32).cast()),
            &mut status_len,
            std::ptr::null_mut(),
        )
        .map_err(|err| format!("WinHttpQueryHeaders failed for '{url}': {err}"))?;
    }
    if !(200..300).contains(&status_code) {
        return Err(format!("HTTP {status_code} while fetching '{url}'"));
    }

    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let mut available: u32 = 0;
        unsafe {
            WinHttpQueryDataAvailable(request.0, &mut available)
                .map_err(|err| format!("WinHttpQueryDataAvailable failed for '{url}': {err}"))?;
        }
        if available == 0 {
            break;
        }
        let to_read = (available as usize).min(buf.len()) as u32;
        let mut read: u32 = 0;
        unsafe {
            WinHttpReadData(request.0, buf.as_mut_ptr().cast(), to_read, &mut read)
                .map_err(|err| format!("WinHttpReadData failed for '{url}': {err}"))?;
        }
        if read == 0 {
            break;
        }
        on_chunk(&buf[..read as usize])?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn perform_get(
    url: &str,
    allow_loopback_http: bool,
    _on_chunk: impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    let _ = parse_url(url, allow_loopback_http)?;
    Err("built-in auto-update HTTP client is only supported on Windows".to_owned())
}

/// Fetches a UTF-8 text document (such as `manifest.json`) up to `max_bytes`.
pub fn fetch_text(
    url: &str,
    max_bytes: usize,
    allow_loopback_http: bool,
) -> Result<String, String> {
    let mut bytes = Vec::new();
    perform_get(url, allow_loopback_http, |chunk| {
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!(
                "response from '{url}' exceeds maximum size of {max_bytes} bytes"
            ));
        }
        bytes.extend_from_slice(chunk);
        Ok(())
    })?;
    String::from_utf8(bytes).map_err(|err| format!("invalid UTF-8 response from '{url}': {err}"))
}

/// Downloads a URL to `dest` via a temporary sibling file, removing partial output on error.
pub fn download_to_file(
    url: &str,
    dest: &Path,
    max_bytes: u64,
    allow_loopback_http: bool,
) -> Result<u64, String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|err| {
            format!(
                "failed to create staging directory '{}': {err}",
                parent.display()
            )
        })?;
    }
    let tmp = dest.with_extension("part");
    let _ = fs::remove_file(&tmp);

    let mut file = File::create(&tmp)
        .map_err(|err| format!("failed to create temp file '{}': {err}", tmp.display()))?;
    let mut total = 0u64;
    let res = perform_get(url, allow_loopback_http, |chunk| {
        total = total.saturating_add(chunk.len() as u64);
        if total > max_bytes {
            return Err(format!(
                "download from '{url}' exceeds maximum size of {max_bytes} bytes"
            ));
        }
        file.write_all(chunk)
            .map_err(|err| format!("failed to write downloaded bytes: {err}"))
    });
    if let Err(err) = res.and_then(|()| {
        file.flush()
            .map_err(|e| format!("failed to flush downloaded file: {e}"))
    }) {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    drop(file);

    let _ = fs::remove_file(dest);
    fs::rename(&tmp, dest).map_err(|err| {
        let _ = fs::remove_file(&tmp);
        format!("failed to finalize download '{}': {err}", dest.display())
    })?;
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_url_accepts_https_and_gated_loopback_http() {
        let parsed = parse_url(
            "https://github.com/wangjq4214/harbor/releases/latest/download/manifest.json",
            false,
        )
        .unwrap();
        assert!(parsed.https);
        assert_eq!(parsed.host, "github.com");
        assert_eq!(parsed.port, 443);
        assert_eq!(
            parsed.path_and_query,
            "/wangjq4214/harbor/releases/latest/download/manifest.json"
        );

        assert!(parse_url("http://127.0.0.1:12345/m.json", false).is_err());
        let local = parse_url("http://127.0.0.1:12345/m.json?a=1", true).unwrap();
        assert!(!local.https);
        assert_eq!(local.host, "127.0.0.1");
        assert_eq!(local.port, 12345);
        assert_eq!(local.path_and_query, "/m.json?a=1");
    }

    #[cfg(windows)]
    #[test]
    fn winhttp_fetches_text_downloads_file_and_cleans_up_on_http_error() {
        use std::io::Read as _;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req_buf = [0u8; 1024];
                let n = stream.read(&mut req_buf).unwrap();
                let req = String::from_utf8_lossy(&req_buf[..n]);
                if req.starts_with("GET /ok ") {
                    let body = "hello-manifest";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                } else if req.starts_with("GET /bin ") {
                    let body = b"abc";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                    stream.write_all(body).unwrap();
                } else {
                    let resp =
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    stream.write_all(resp.as_bytes()).unwrap();
                }
            }
        });

        let text = fetch_text(&format!("http://{addr}/ok"), 1024, true).unwrap();
        assert_eq!(text, "hello-manifest");

        let dir = tempfile::tempdir().unwrap();
        let ok_path = dir.path().join("pkg.bin");
        let bytes = download_to_file(&format!("http://{addr}/bin"), &ok_path, 1024, true).unwrap();
        assert_eq!(bytes, 3);
        assert_eq!(fs::read(&ok_path).unwrap(), b"abc");

        let err_path = dir.path().join("bad.bin");
        assert!(
            download_to_file(&format!("http://{addr}/missing"), &err_path, 1024, true).is_err()
        );
        assert!(!err_path.exists());
        assert!(!err_path.with_extension("part").exists());

        handle.join().unwrap();
    }
}
