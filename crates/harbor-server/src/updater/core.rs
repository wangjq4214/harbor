//! Pure channel-aware auto-update policy, manifest validation, comparison, and SHA-256 checks.

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use harbor_config::{UpdateChannel, UpdateSettings};
use serde_json::Value;

pub const DEFAULT_RELEASE_REPO_BASE: &str = "https://github.com/wangjq4214/harbor/releases";
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
pub const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;

/// Concrete release channel tracked by Harbor's auto-updater.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseChannel {
    Stable,
    Nightly,
}

impl ReleaseChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Nightly => "nightly",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "stable" => Some(Self::Stable),
            "nightly" => Some(Self::Nightly),
            _ => None,
        }
    }

    pub fn manifest_url(self, releases_base_url: &str) -> String {
        let base = releases_base_url.trim_end_matches('/');
        match self {
            Self::Stable => format!("{base}/latest/download/manifest.json"),
            Self::Nightly => format!("{base}/download/nightly/manifest.json"),
        }
    }
}

/// Semantic `MAJOR.MINOR.PATCH` version representable by Windows Installer.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct SemVer {
    pub major: u16,
    pub minor: u16,
    pub patch: u16,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let mut parts = raw.trim().split('.');
        let major = parse_canonical_u16(parts.next()?)?;
        let minor = parse_canonical_u16(parts.next()?)?;
        let patch = parse_canonical_u16(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }
}

fn parse_canonical_u16(raw: &str) -> Option<u16> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if raw.len() > 1 && raw.starts_with('0') {
        return None;
    }
    raw.parse::<u16>().ok()
}

/// Compile-time build identity embedded in `harbor.exe` and `harbor-server.exe`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BuildIdentity {
    pub version: String,
    pub channel: Option<ReleaseChannel>,
    pub commit: Option<String>,
    pub build_number: Option<u64>,
}

impl BuildIdentity {
    pub fn current() -> Self {
        let channel = match env!("HARBOR_BUILD_CHANNEL") {
            "" => None,
            raw => ReleaseChannel::parse(raw),
        };
        let commit = match env!("HARBOR_BUILD_COMMIT") {
            "" => None,
            raw => Some(raw.to_ascii_lowercase()),
        };
        let build_number = match env!("HARBOR_BUILD_NUMBER") {
            "" => None,
            raw => raw.parse::<u64>().ok(),
        };
        Self {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            channel,
            commit,
            build_number,
        }
    }

    pub fn is_packaged(&self) -> bool {
        self.channel.is_some()
    }

    pub fn display_version(&self) -> String {
        let mut out = self.version.clone();
        if self.channel == Some(ReleaseChannel::Nightly) {
            out.push_str("-nightly");
            if let Some(num) = self.build_number {
                out.push('.');
                out.push_str(&num.to_string());
            }
        } else if let Some(num) = self.build_number {
            out.push_str("-build.");
            out.push_str(&num.to_string());
        }
        if let Some(commit) = self.commit.as_deref() {
            let short = &commit[..commit.len().min(7)];
            out.push('+');
            out.push_str(short);
        }
        out
    }
}

/// MSI installation scope matching `installer/windows/Harbor.wxs`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MsiScope {
    PerUser,
    PerMachine,
}

/// Runtime installation layout detected for the current binary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InstallKind {
    Portable {
        root_dir: PathBuf,
    },
    Msi {
        scope: MsiScope,
        install_dir: PathBuf,
        product_code: Option<String>,
    },
    UnpackagedDev {
        exe_dir: PathBuf,
    },
}

impl InstallKind {
    pub fn is_msi(&self) -> bool {
        matches!(self, Self::Msi { .. })
    }

    pub fn is_portable(&self) -> bool {
        matches!(self, Self::Portable { .. })
    }

    pub fn uses_portable_zip_asset(&self) -> bool {
        !self.is_msi()
    }
}

/// Effective channel resolution output for background or manual update checks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChannelPlan {
    pub target_channel: ReleaseChannel,
    pub auto_background_enabled: bool,
    /// Set when `config.toml` explicitly pins a channel different from `target_channel`.
    pub config_pinned_channel: Option<ReleaseChannel>,
}

/// Resolves the effective update channel without ever mutating `config.toml`.
pub fn resolve_channel_plan(
    local: &BuildIdentity,
    settings: UpdateSettings,
    session_override: Option<ReleaseChannel>,
    manual_request: Option<ReleaseChannel>,
) -> ChannelPlan {
    let configured = match settings.channel {
        UpdateChannel::Auto => None,
        UpdateChannel::Stable => Some(ReleaseChannel::Stable),
        UpdateChannel::Nightly => Some(ReleaseChannel::Nightly),
    };
    let target_channel = manual_request
        .or(session_override)
        .or(configured)
        .or(local.channel)
        .unwrap_or(ReleaseChannel::Stable);
    let config_pinned_channel = configured.filter(|pin| *pin != target_channel);
    let auto_background_enabled = settings.check && local.is_packaged();
    ChannelPlan {
        target_channel,
        auto_background_enabled,
        config_pinned_channel,
    }
}

/// Validated asset descriptor from a `schema_version: 1` release manifest.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManifestAsset {
    pub name: String,
    pub sha256: String,
    pub size: u64,
    pub download_url: String,
}

/// Validated `schema_version: 1` release manifest shared by `stable` and `nightly`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReleaseManifest {
    pub schema_version: u64,
    pub channel: ReleaseChannel,
    pub tag: String,
    pub version: String,
    pub semver: SemVer,
    pub display_version: String,
    pub build_number: Option<u64>,
    pub commit: String,
    pub published_at: String,
    pub run_url: String,
    pub msi: ManifestAsset,
    pub portable_zip: ManifestAsset,
}

impl ReleaseManifest {
    pub fn asset_for(&self, install: &InstallKind) -> &ManifestAsset {
        if install.uses_portable_zip_asset() {
            &self.portable_zip
        } else {
            &self.msi
        }
    }
}

/// Result of comparing local build metadata against a remote channel manifest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpdateComparison {
    UpToDate,
    Available {
        is_channel_switch: bool,
        is_msi_downgrade: bool,
    },
}

/// Compares the running binary identity against a validated remote manifest.
pub fn compare_update(
    local: &BuildIdentity,
    remote: &ReleaseManifest,
    install_kind: &InstallKind,
) -> UpdateComparison {
    let local_semver = SemVer::parse(&local.version);
    if local.channel != Some(remote.channel) {
        let is_msi_downgrade =
            install_kind.is_msi() && local_semver.is_some_and(|local_v| remote.semver < local_v);
        return UpdateComparison::Available {
            is_channel_switch: true,
            is_msi_downgrade,
        };
    }

    match remote.channel {
        ReleaseChannel::Stable => {
            if local_semver.is_some_and(|local_v| remote.semver > local_v) {
                UpdateComparison::Available {
                    is_channel_switch: false,
                    is_msi_downgrade: false,
                }
            } else {
                UpdateComparison::UpToDate
            }
        }
        ReleaseChannel::Nightly => {
            if local_semver.is_some_and(|local_v| remote.semver > local_v) {
                return UpdateComparison::Available {
                    is_channel_switch: false,
                    is_msi_downgrade: false,
                };
            }
            if local_semver.is_some_and(|local_v| remote.semver < local_v) {
                return UpdateComparison::UpToDate;
            }
            if let (Some(local_num), Some(remote_num)) = (local.build_number, remote.build_number) {
                if remote_num > local_num {
                    return UpdateComparison::Available {
                        is_channel_switch: false,
                        is_msi_downgrade: false,
                    };
                }
                if remote_num < local_num {
                    return UpdateComparison::UpToDate;
                }
            }
            match local.commit.as_deref() {
                Some(local_sha) if commits_match(local_sha, &remote.commit) => {
                    UpdateComparison::UpToDate
                }
                _ => UpdateComparison::Available {
                    is_channel_switch: false,
                    is_msi_downgrade: false,
                },
            }
        }
    }
}

fn commits_match(local_sha: &str, remote_sha: &str) -> bool {
    let a = local_sha.to_ascii_lowercase();
    let b = remote_sha.to_ascii_lowercase();
    if a.len() == b.len() {
        a == b
    } else if a.len() < b.len() {
        b.starts_with(&a)
    } else {
        a.starts_with(&b)
    }
}

/// Validates a manifest/asset URL: HTTPS is mandatory unless `allow_loopback_http` is enabled for tests.
pub fn validate_download_url(url: &str, allow_loopback_http: bool) -> Result<(), String> {
    if url.is_empty() || url.chars().any(char::is_whitespace) {
        return Err("URL must be non-empty without whitespace".to_owned());
    }
    if let Some(rest) = url.strip_prefix("https://") {
        if rest.is_empty() {
            return Err("HTTPS URL host is missing".to_owned());
        }
        return Ok(());
    }
    if allow_loopback_http
        && (url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:"))
    {
        return Ok(());
    }
    Err(format!("update URL must use https://, got '{url}'"))
}

fn require_string(obj: &serde_json::Map<String, Value>, key: &str) -> Result<String, String> {
    let value = obj
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("manifest field '{key}' must be a string"))?;
    if value.trim().is_empty() {
        return Err(format!("manifest field '{key}' must be non-empty"));
    }
    Ok(value.to_owned())
}

fn parse_sha256_hex(raw: &str, label: &str) -> Result<String, String> {
    let normalized = raw.to_ascii_lowercase();
    if normalized.len() != 64 || !normalized.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("{label} must be a 64-character hex SHA-256 digest"));
    }
    Ok(normalized)
}

fn parse_asset(
    assets: &serde_json::Map<String, Value>,
    key: &str,
    allow_loopback_http: bool,
) -> Result<ManifestAsset, String> {
    let obj = assets
        .get(key)
        .and_then(Value::as_object)
        .ok_or_else(|| format!("manifest field 'assets.{key}' must be an object"))?;
    let name = require_string(obj, "name")?;
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return Err(format!(
            "manifest field 'assets.{key}.name' contains invalid path characters"
        ));
    }
    let sha256 = parse_sha256_hex(
        &require_string(obj, "sha256")?,
        &format!("assets.{key}.sha256"),
    )?;
    let size = obj
        .get("size")
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("manifest field 'assets.{key}.size' must be a positive integer"))?;
    if size == 0 || size > MAX_PACKAGE_BYTES {
        return Err(format!(
            "manifest field 'assets.{key}.size' ({size}) is out of allowed bounds"
        ));
    }
    let download_url = require_string(obj, "download_url")?;
    validate_download_url(&download_url, allow_loopback_http)?;
    Ok(ManifestAsset {
        name,
        sha256,
        size,
        download_url,
    })
}

/// Strictly parses and validates a `schema_version: 1` release manifest JSON document.
pub fn parse_manifest_json(
    raw: &str,
    expected_channel: ReleaseChannel,
    allow_loopback_http: bool,
) -> Result<ReleaseManifest, String> {
    if raw.len() > MAX_MANIFEST_BYTES {
        return Err(format!(
            "manifest exceeds maximum size of {MAX_MANIFEST_BYTES} bytes"
        ));
    }
    let value: Value =
        serde_json::from_str(raw).map_err(|err| format!("invalid manifest JSON: {err}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "manifest root must be a JSON object".to_owned())?;
    let schema_version = obj
        .get("schema_version")
        .and_then(Value::as_u64)
        .ok_or_else(|| "manifest field 'schema_version' must be an integer".to_owned())?;
    if schema_version != 1 {
        return Err(format!(
            "unsupported manifest schema_version {schema_version}; expected 1"
        ));
    }
    let channel_raw = require_string(obj, "channel")?;
    let channel = ReleaseChannel::parse(&channel_raw)
        .ok_or_else(|| format!("unsupported manifest channel '{channel_raw}'"))?;
    if channel != expected_channel {
        return Err(format!(
            "manifest channel '{}' does not match requested channel '{}'",
            channel.as_str(),
            expected_channel.as_str()
        ));
    }
    let tag = require_string(obj, "tag")?;
    let version = require_string(obj, "version")?;
    let semver = SemVer::parse(&version).ok_or_else(|| {
        format!("invalid manifest version '{version}'; expected MAJOR.MINOR.PATCH")
    })?;
    let display_version = require_string(obj, "display_version")?;
    let build_number = match obj.get("build_number") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let n = v.as_u64().ok_or_else(|| {
                "manifest field 'build_number' must be a positive integer or null".to_owned()
            })?;
            if n == 0 {
                return Err("manifest field 'build_number' must be greater than zero".to_owned());
            }
            Some(n)
        }
    };
    let commit = require_string(obj, "commit")?.to_ascii_lowercase();
    if commit.len() != 40 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("manifest field 'commit' must be a 40-character hexadecimal SHA".to_owned());
    }
    let published_at = require_string(obj, "published_at")?;
    let run_url = require_string(obj, "run_url")?;
    validate_download_url(&run_url, allow_loopback_http)?;

    let assets = obj
        .get("assets")
        .and_then(Value::as_object)
        .ok_or_else(|| "manifest field 'assets' must be an object".to_owned())?;
    let msi = parse_asset(assets, "msi", allow_loopback_http)?;
    let portable_zip = parse_asset(assets, "portable_zip", allow_loopback_http)?;

    Ok(ReleaseManifest {
        schema_version,
        channel,
        tag,
        version,
        semver,
        display_version,
        build_number,
        commit,
        published_at,
        run_url,
        msi,
        portable_zip,
    })
}

/// Computes lowercase hex SHA-256 and exact byte count by streaming `path`.
pub fn sha256_file(path: &Path) -> std::io::Result<(String, u64)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        total = total.saturating_add(read as u64);
    }
    Ok((hex_lower(&hasher.finalize()), total))
}

/// Verifies a staged file matches both expected byte size and lowercase SHA-256 hex digest.
pub fn verify_file_sha256_and_size(
    path: &Path,
    expected_sha256: &str,
    expected_size: u64,
) -> Result<(), String> {
    let expected = parse_sha256_hex(expected_sha256, "expected_sha256")?;
    let (actual_sha, actual_size) = sha256_file(path).map_err(|err| {
        format!(
            "failed to read downloaded package '{}': {err}",
            path.display()
        )
    })?;
    if actual_size != expected_size {
        return Err(format!(
            "downloaded package size mismatch: expected {expected_size} bytes, got {actual_size} bytes"
        ));
    }
    if actual_sha != expected {
        return Err(format!(
            "downloaded package SHA-256 mismatch: expected {expected}, got {actual_sha}"
        ));
    }
    Ok(())
}

pub fn hex_lower(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0x0f) as usize] as char);
    }
    out
}

/// Compact FIPS 180-4 SHA-256 implementation requiring no external crate.
pub struct Sha256 {
    state: [u32; 8],
    len_bits: u64,
    buf: [u8; 64],
    buf_len: usize,
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    pub fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            len_bits: 0,
            buf: [0u8; 64],
            buf_len: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.len_bits = self.len_bits.wrapping_add((data.len() as u64) * 8);
        while !data.is_empty() {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let len_bits = self.len_bits;
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..].fill(0);
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&len_bits.to_be_bytes());
        let block = self.buf;
        self.compress(&block);

        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA_A: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
    const SHA_B: &str = "1111111111111111111111111111111111111111";
    const DIGEST_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn sample_manifest_json(
        channel: &str,
        tag: &str,
        version: &str,
        build_number: Option<u64>,
        commit: &str,
        url_base: &str,
    ) -> String {
        let bn = build_number
            .map(|n| n.to_string())
            .unwrap_or_else(|| "null".to_owned());
        format!(
            r#"{{
                "schema_version": 1,
                "channel": "{channel}",
                "tag": "{tag}",
                "version": "{version}",
                "display_version": "{version}",
                "build_number": {bn},
                "commit": "{commit}",
                "published_at": "2026-12-29T00:00:00Z",
                "run_url": "{url_base}/actions/runs/1",
                "assets": {{
                    "msi": {{
                        "name": "harbor.msi",
                        "sha256": "{DIGEST_ABC}",
                        "size": 3,
                        "download_url": "{url_base}/harbor.msi"
                    }},
                    "portable_zip": {{
                        "name": "harbor-portable.zip",
                        "sha256": "{DIGEST_ABC}",
                        "size": 3,
                        "download_url": "{url_base}/harbor-portable.zip"
                    }}
                }}
            }}"#
        )
    }

    #[test]
    fn channel_plan_auto_manual_dev_and_pin_warning() {
        let stable_bin = BuildIdentity {
            version: "0.2.2".into(),
            channel: Some(ReleaseChannel::Stable),
            commit: Some(SHA_A.into()),
            build_number: None,
        };
        let nightly_bin = BuildIdentity {
            version: "0.2.2".into(),
            channel: Some(ReleaseChannel::Nightly),
            commit: Some(SHA_A.into()),
            build_number: Some(10),
        };
        let dev_bin = BuildIdentity {
            version: "0.2.2".into(),
            channel: None,
            commit: None,
            build_number: None,
        };

        let auto_defaults = UpdateSettings::default();
        assert_eq!(
            resolve_channel_plan(&stable_bin, auto_defaults, None, None),
            ChannelPlan {
                target_channel: ReleaseChannel::Stable,
                auto_background_enabled: true,
                config_pinned_channel: None,
            }
        );
        assert_eq!(
            resolve_channel_plan(&nightly_bin, auto_defaults, None, None),
            ChannelPlan {
                target_channel: ReleaseChannel::Nightly,
                auto_background_enabled: true,
                config_pinned_channel: None,
            }
        );
        assert_eq!(
            resolve_channel_plan(&dev_bin, auto_defaults, None, None),
            ChannelPlan {
                target_channel: ReleaseChannel::Stable,
                auto_background_enabled: false,
                config_pinned_channel: None,
            }
        );

        let pinned_stable = UpdateSettings {
            channel: UpdateChannel::Stable,
            check: true,
            check_interval_hours: 24,
        };
        assert_eq!(
            resolve_channel_plan(
                &stable_bin,
                pinned_stable,
                Some(ReleaseChannel::Nightly),
                None
            ),
            ChannelPlan {
                target_channel: ReleaseChannel::Nightly,
                auto_background_enabled: true,
                config_pinned_channel: Some(ReleaseChannel::Stable),
            }
        );
        assert_eq!(
            resolve_channel_plan(
                &nightly_bin,
                pinned_stable,
                None,
                Some(ReleaseChannel::Nightly)
            ),
            ChannelPlan {
                target_channel: ReleaseChannel::Nightly,
                auto_background_enabled: true,
                config_pinned_channel: Some(ReleaseChannel::Stable),
            }
        );
    }

    #[test]
    fn compare_update_covers_stable_nightly_same_version_switch_and_msi_downgrade() {
        let msi = InstallKind::Msi {
            scope: MsiScope::PerUser,
            install_dir: PathBuf::from(r"C:\Apps\Harbor"),
            product_code: Some("{1234}".into()),
        };
        let portable = InstallKind::Portable {
            root_dir: PathBuf::from(r"C:\Portable\Harbor"),
        };

        let stable_022 = BuildIdentity {
            version: "0.2.2".into(),
            channel: Some(ReleaseChannel::Stable),
            commit: Some(SHA_A.into()),
            build_number: None,
        };
        let nightly_022_10 = BuildIdentity {
            version: "0.2.2".into(),
            channel: Some(ReleaseChannel::Nightly),
            commit: Some(SHA_A.into()),
            build_number: Some(10),
        };
        let nightly_023_10 = BuildIdentity {
            version: "0.2.3".into(),
            channel: Some(ReleaseChannel::Nightly),
            commit: Some(SHA_A.into()),
            build_number: Some(10),
        };

        let remote_stable_022 = parse_manifest_json(
            &sample_manifest_json(
                "stable",
                "v0.2.2",
                "0.2.2",
                None,
                SHA_A,
                "https://github.com/wangjq4214/harbor",
            ),
            ReleaseChannel::Stable,
            false,
        )
        .unwrap();
        let remote_stable_023 = parse_manifest_json(
            &sample_manifest_json(
                "stable",
                "v0.2.3",
                "0.2.3",
                None,
                SHA_B,
                "https://github.com/wangjq4214/harbor",
            ),
            ReleaseChannel::Stable,
            false,
        )
        .unwrap();
        let remote_nightly_022_10 = parse_manifest_json(
            &sample_manifest_json(
                "nightly",
                "nightly",
                "0.2.2",
                Some(10),
                SHA_A,
                "https://github.com/wangjq4214/harbor",
            ),
            ReleaseChannel::Nightly,
            false,
        )
        .unwrap();
        let remote_nightly_022_11 = parse_manifest_json(
            &sample_manifest_json(
                "nightly",
                "nightly",
                "0.2.2",
                Some(11),
                SHA_B,
                "https://github.com/wangjq4214/harbor",
            ),
            ReleaseChannel::Nightly,
            false,
        )
        .unwrap();

        assert_eq!(
            compare_update(&stable_022, &remote_stable_022, &msi),
            UpdateComparison::UpToDate
        );
        assert_eq!(
            compare_update(&stable_022, &remote_stable_023, &msi),
            UpdateComparison::Available {
                is_channel_switch: false,
                is_msi_downgrade: false,
            }
        );
        assert_eq!(
            compare_update(&nightly_022_10, &remote_nightly_022_10, &msi),
            UpdateComparison::UpToDate
        );
        assert_eq!(
            compare_update(&nightly_022_10, &remote_nightly_022_11, &msi),
            UpdateComparison::Available {
                is_channel_switch: false,
                is_msi_downgrade: false,
            }
        );
        // Same-version cross-channel transitions are valid.
        assert_eq!(
            compare_update(&stable_022, &remote_nightly_022_10, &msi),
            UpdateComparison::Available {
                is_channel_switch: true,
                is_msi_downgrade: false,
            }
        );
        assert_eq!(
            compare_update(&nightly_022_10, &remote_stable_022, &msi),
            UpdateComparison::Available {
                is_channel_switch: true,
                is_msi_downgrade: false,
            }
        );
        // Strictly higher MAJOR.MINOR.PATCH nightly -> lower stable flags downgrade only for MSI.
        assert_eq!(
            compare_update(&nightly_023_10, &remote_stable_022, &msi),
            UpdateComparison::Available {
                is_channel_switch: true,
                is_msi_downgrade: true,
            }
        );
        assert_eq!(
            compare_update(&nightly_023_10, &remote_stable_022, &portable),
            UpdateComparison::Available {
                is_channel_switch: true,
                is_msi_downgrade: false,
            }
        );
    }

    #[test]
    fn manifest_validation_rejects_bad_schema_http_channel_and_digest() {
        let http = sample_manifest_json(
            "stable",
            "v0.2.2",
            "0.2.2",
            None,
            SHA_A,
            "http://example.com",
        );
        assert!(parse_manifest_json(&http, ReleaseChannel::Stable, false).is_err());
        assert!(parse_manifest_json(&http, ReleaseChannel::Stable, true).is_err());

        let wrong_schema = sample_manifest_json(
            "stable",
            "v0.2.2",
            "0.2.2",
            None,
            SHA_A,
            "https://example.com",
        )
        .replace("\"schema_version\": 1", "\"schema_version\": 2");
        assert!(parse_manifest_json(&wrong_schema, ReleaseChannel::Stable, false).is_err());

        let wrong_channel = sample_manifest_json(
            "nightly",
            "nightly",
            "0.2.2",
            Some(1),
            SHA_A,
            "https://example.com",
        );
        assert!(parse_manifest_json(&wrong_channel, ReleaseChannel::Stable, false).is_err());

        let bad_digest = sample_manifest_json(
            "stable",
            "v0.2.2",
            "0.2.2",
            None,
            SHA_A,
            "https://example.com",
        )
        .replace(DIGEST_ABC, "not-a-sha");
        assert!(parse_manifest_json(&bad_digest, ReleaseChannel::Stable, false).is_err());

        let loopback = sample_manifest_json(
            "stable",
            "v0.2.2",
            "0.2.2",
            None,
            SHA_A,
            "http://127.0.0.1:8080",
        );
        assert!(parse_manifest_json(&loopback, ReleaseChannel::Stable, false).is_err());
        assert!(parse_manifest_json(&loopback, ReleaseChannel::Stable, true).is_ok());
    }

    #[test]
    fn sha256_matches_fips_vectors_and_verifies_file_size_and_digest() {
        let mut h = Sha256::new();
        assert_eq!(
            hex_lower(&h.finalize()),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        h = Sha256::new();
        h.update(b"abc");
        assert_eq!(hex_lower(&h.finalize()), DIGEST_ABC);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pkg.bin");
        std::fs::write(&path, b"abc").unwrap();
        assert!(verify_file_sha256_and_size(&path, DIGEST_ABC, 3).is_ok());
        assert!(verify_file_sha256_and_size(&path, DIGEST_ABC, 4).is_err());
        std::fs::write(&path, b"abd").unwrap();
        assert!(verify_file_sha256_and_size(&path, DIGEST_ABC, 3).is_err());
    }
}
