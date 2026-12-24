//! Strict OSC 7577 v0.6 program-resume parser and plain SHA-256 verifier.
//!
//! Authentication uses plain `SHA-256(body_before_mac + ":" + token)` encoded as 64 lowercase
//! hex characters (explicitly NOT RFC 2104 HMAC), per OSC 7577 v0.6.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::events::Osc7577Event;

const MAX_CLOCK_SKEW_SECS: u64 = 60;
const MAX_ARGV_ELEMENTS: usize = 128;
const MAC_SEPARATOR: &[u8] = b":mac=";

/// Session-scoped OSC 7577 authentication and monotonic timestamp state.
///
/// Intentionally survives VT resets (`RIS`, `DECSTR`, alt-screen swap, erase, `OSC 133`)
/// because unauthenticated terminal output must not clear or disarm resume state.
pub(crate) struct Osc7577State {
    token: Option<harbor_pty::Osc7577Token>,
    last_accepted_time_by_pid: HashMap<u32, u64>,
    clock: fn() -> u64,
}

impl Default for Osc7577State {
    fn default() -> Self {
        Self {
            token: None,
            last_accepted_time_by_pid: HashMap::new(),
            clock: system_unix_seconds,
        }
    }
}

impl std::fmt::Debug for Osc7577State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Osc7577State")
            .field("has_token", &self.token.is_some())
            .field("tracked_pids", &self.last_accepted_time_by_pid.len())
            .finish()
    }
}

impl Osc7577State {
    pub(crate) fn set_token(&mut self, token: Option<harbor_pty::Osc7577Token>) {
        self.token = token;
    }

    pub(crate) fn clear_session(&mut self) {
        self.token = None;
        self.last_accepted_time_by_pid.clear();
    }

    #[cfg(test)]
    pub(crate) fn set_clock(&mut self, clock: fn() -> u64) {
        self.clock = clock;
    }

    /// Parses and authenticates one complete `OSC 7577 ; <payload> ST` body.
    ///
    /// Returns `None` for **Ignore** outcomes (zero mutation), or `Some(Osc7577Event)`
    /// for accepted `Report` / `Clear` or post-MAC/time **Reject** outcomes.
    pub(crate) fn process(&mut self, payload: &[u8]) -> Option<Osc7577Event> {
        if payload == b"?" {
            return None;
        }
        let token = self.token.as_ref()?;

        // 1. Require final `:mac=<64 lower hex>` and verify plain SHA-256 before decoding anything.
        let mac_pos = find_last_subslice(payload, MAC_SEPARATOR)?;
        let before_mac = &payload[..mac_pos];
        let mac_hex = &payload[mac_pos + MAC_SEPARATOR.len()..];
        if before_mac.is_empty() {
            return None;
        }
        let expected_mac = decode_hex_32_lower(mac_hex)?;
        let computed_mac = sha256_parts(&[before_mac, b":", token.as_str().as_bytes()]);
        if !ct_eq(&computed_mac, &expected_mac) {
            return None;
        }

        // 2. Validate `time` (required, unique, `[1-9][0-9]*`, within ±60s of clock).
        let time = extract_unique_u64(before_mac, b"time")?;
        let now = (self.clock)();
        if time.abs_diff(now) > MAX_CLOCK_SKEW_SECS {
            return None;
        }

        // 3. Extract `pid` (must be unique and fit `u32` so Reject has an unambiguous owner).
        let pid = extract_unique_u32(before_mac, b"pid")?;
        if self
            .last_accepted_time_by_pid
            .get(&pid)
            .is_some_and(|&prev| time < prev)
        {
            return None;
        }

        // 4. Post-MAC/time failures emit `Rejected { pid, time }` without updating monotonic state.
        let reject = || Some(Osc7577Event::Rejected { pid, time });

        let mut seen_keys: Vec<&[u8]> = Vec::with_capacity(8);
        seen_keys.push(b"mac");

        let mut argv_raw: Option<&[u8]> = None;
        let mut cwd_raw: Option<&[u8]> = None;
        let mut clear_raw: Option<&[u8]> = None;
        let mut need_raw: Option<&[u8]> = None;

        for pair in before_mac.split(|&b| b == b':') {
            let Some(eq_pos) = pair.iter().position(|&b| b == b'=') else {
                return reject();
            };
            let key = &pair[..eq_pos];
            let value = &pair[eq_pos + 1..];
            if !is_valid_key(key) || !is_valid_value(value) {
                return reject();
            }
            if seen_keys.contains(&key) {
                return reject();
            }
            seen_keys.push(key);

            match key {
                b"argv" => argv_raw = Some(value),
                b"cwd" => cwd_raw = Some(value),
                b"clear" => clear_raw = Some(value),
                b"need" => need_raw = Some(value),
                b"pid" | b"time" => {}
                // Unknown keys are ignored unless named in `need`.
                _ => {}
            }
        }

        if let Some(need_bytes) = need_raw {
            if need_bytes.is_empty() {
                return reject();
            }
            for item in need_bytes.split(|&b| b == b',') {
                if !matches!(
                    item,
                    b"pid" | b"time" | b"mac" | b"argv" | b"cwd" | b"clear" | b"need"
                ) {
                    return reject();
                }
            }
        }

        let cwd = match cwd_raw {
            Some(encoded) => {
                let Some(decoded) = decode_base64_utf8_no_control(encoded) else {
                    return reject();
                };
                if !is_windows_absolute_path(&decoded) {
                    return reject();
                }
                Some(decoded)
            }
            None => None,
        };

        match (argv_raw, clear_raw) {
            (None, Some(b"1")) => {
                self.last_accepted_time_by_pid.insert(pid, time);
                Some(Osc7577Event::Clear { pid, time })
            }
            (Some(encoded_argv), None) => {
                if encoded_argv.is_empty() {
                    return reject();
                }
                let mut argv = Vec::new();
                for (index, element) in encoded_argv.split(|&b| b == b',').enumerate() {
                    if argv.len() >= MAX_ARGV_ELEMENTS {
                        return reject();
                    }
                    let Some(decoded) = decode_base64_utf8_no_control(element) else {
                        return reject();
                    };
                    if index == 0
                        && !is_bare_command_name(&decoded)
                        && !is_windows_absolute_path(&decoded)
                    {
                        return reject();
                    }
                    argv.push(decoded);
                }
                self.last_accepted_time_by_pid.insert(pid, time);
                Some(Osc7577Event::Report {
                    pid,
                    time,
                    argv,
                    cwd,
                })
            }
            _ => reject(),
        }
    }
}

fn system_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn find_last_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .rposition(|window| window == needle)
}

fn is_valid_key(key: &[u8]) -> bool {
    !key.is_empty() && key.iter().all(u8::is_ascii_lowercase)
}

fn is_valid_value(value: &[u8]) -> bool {
    value.iter().all(|&b| {
        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b',' | b'+' | b'/' | b'=' | b'-')
    })
}

fn parse_positive_decimal_u64(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() || !(b'1'..=b'9').contains(&bytes[0]) {
        return None;
    }
    if !bytes[1..].iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse::<u64>().ok()
}

fn extract_unique_u64(before_mac: &[u8], target_key: &[u8]) -> Option<u64> {
    let mut found = None;
    for pair in before_mac.split(|&b| b == b':') {
        let Some(eq_pos) = pair.iter().position(|&b| b == b'=') else {
            continue;
        };
        if &pair[..eq_pos] == target_key {
            if found.is_some() {
                return None;
            }
            found = Some(parse_positive_decimal_u64(&pair[eq_pos + 1..])?);
        }
    }
    found
}

fn extract_unique_u32(before_mac: &[u8], target_key: &[u8]) -> Option<u32> {
    u32::try_from(extract_unique_u64(before_mac, target_key)?).ok()
}

fn decode_hex_32_lower(hex: &[u8]) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0_u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = hex_nibble_lower(hex[i * 2])?;
        let lo = hex_nibble_lower(hex[i * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble_lower(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0_u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn is_bare_command_name(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && !s.bytes().any(|b| matches!(b, b'/' | b'\\' | b':'))
}

fn is_windows_absolute_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        return true;
    }
    if let Some(rest) = s.strip_prefix(r"\\") {
        let mut parts = rest.split('\\');
        if let (Some(server), Some(share)) = (parts.next(), parts.next()) {
            return !server.is_empty()
                && !share.is_empty()
                && !server.contains('/')
                && !share.contains('/');
        }
    }
    false
}

/// Decodes standard base64 (optional valid padding, non-zero pad bits rejected) into
/// control-character-free UTF-8 text. Empty input yields `Some(String::new())`.
fn decode_base64_utf8_no_control(data: &[u8]) -> Option<String> {
    if data.is_empty() {
        return Some(String::new());
    }
    let symbols = data
        .iter()
        .rposition(|&b| b != b'=')
        .map_or(0, |idx| idx + 1);
    let padding = data.len() - symbols;
    let remainder = symbols % 4;
    if remainder == 1
        || padding > 2
        || (padding != 0 && (!data.len().is_multiple_of(4) || padding != 4 - remainder))
    {
        return None;
    }
    let payload = &data[..symbols];
    if (remainder == 2 && b64_sextet(*payload.last()?)? & 0x0f != 0)
        || (remainder == 3 && b64_sextet(*payload.last()?)? & 0x03 != 0)
    {
        return None;
    }

    let decoded_len = symbols / 4 * 3 + remainder.saturating_sub(1);
    let mut out = Vec::with_capacity(decoded_len);
    for chunk in payload.chunks(4) {
        let a = b64_sextet(chunk[0])?;
        let b = b64_sextet(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if let Some(&c_byte) = chunk.get(2) {
            let c = b64_sextet(c_byte)?;
            out.push((b << 4) | (c >> 2));
            if let Some(&d_byte) = chunk.get(3) {
                let d = b64_sextet(d_byte)?;
                out.push((c << 6) | d);
            }
        }
    }

    let text = String::from_utf8(out).ok()?;
    if text.chars().any(char::is_control) {
        return None;
    }
    Some(text)
}

fn b64_sextet(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

// ── Pure-Rust FIPS 180-4 SHA-256 ──────────────────────────────────────────────

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffer_len: usize,
    total_bytes: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09_e667,
                0xbb67_ae85,
                0x3c6e_f372,
                0xa54f_f53a,
                0x510e_527f,
                0x9b05_688c,
                0x1f83_d9ab,
                0x5be0_cd19,
            ],
            buffer: [0_u8; 64],
            buffer_len: 0,
            total_bytes: 0,
        }
    }

    fn update(&mut self, mut input: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(input.len() as u64);
        if self.buffer_len > 0 {
            let take = input.len().min(64 - self.buffer_len);
            self.buffer[self.buffer_len..self.buffer_len + take].copy_from_slice(&input[..take]);
            self.buffer_len += take;
            input = &input[take..];
            if self.buffer_len == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buffer_len = 0;
            }
        }
        while input.len() >= 64 {
            let block: [u8; 64] = input[..64].try_into().expect("slice len checked");
            self.compress(&block);
            input = &input[64..];
        }
        if !input.is_empty() {
            self.buffer[..input.len()].copy_from_slice(input);
            self.buffer_len = input.len();
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.buffer[self.buffer_len] = 0x80;
        self.buffer_len += 1;
        if self.buffer_len > 56 {
            self.buffer[self.buffer_len..].fill(0);
            let block = self.buffer;
            self.compress(&block);
            self.buffer.fill(0);
        } else {
            self.buffer[self.buffer_len..56].fill(0);
        }
        self.buffer[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buffer;
        self.compress(&block);

        let mut digest = [0_u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            digest[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        digest
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0_u32; 64];
        for (i, slot) in w[..16].iter_mut().enumerate() {
            *slot = u32::from_be_bytes(block[i * 4..i * 4 + 4].try_into().expect("chunk len 4"));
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

pub(crate) fn sha256_parts(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::TerminalOutputEvent;
    use crate::parser::TerminalParser;
    use crate::screen::Screen;

    const TEST_TOKEN: &str = "dummy-token-replace-me";
    const TEST_NOW: u64 = 1_795_543_200;

    fn test_clock() -> u64 {
        TEST_NOW
    }

    fn state_with_token() -> Osc7577State {
        let mut state = Osc7577State::default();
        state.set_token(harbor_pty::Osc7577Token::new(TEST_TOKEN.to_owned()));
        state.set_clock(test_clock);
        state
    }

    fn hex_lower(bytes: &[u8]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
        out
    }

    fn sign(body: &str) -> Vec<u8> {
        let digest = sha256_parts(&[body.as_bytes(), b":", TEST_TOKEN.as_bytes()]);
        format!("{body}:mac={}", hex_lower(&digest)).into_bytes()
    }

    fn b64_encode(input: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity((input.len() * 4).div_ceil(3) + 2);
        for chunk in input.chunks(3) {
            let b0 = chunk[0] as usize;
            let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
            let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
            let n = (b0 << 16) | (b1 << 8) | b2;
            out.push(TABLE[(n >> 18) & 0x3f] as char);
            out.push(TABLE[(n >> 12) & 0x3f] as char);
            if chunk.len() > 1 {
                out.push(TABLE[(n >> 6) & 0x3f] as char);
            } else {
                out.push('=');
            }
            if chunk.len() > 2 {
                out.push(TABLE[n & 0x3f] as char);
            } else {
                out.push('=');
            }
        }
        out
    }

    #[test]
    fn sha256_matches_fips_known_answers() {
        assert_eq!(
            hex_lower(&sha256_parts(&[])),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex_lower(&sha256_parts(&[b"abc"])),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn official_v06_vectors_and_windows_cwd_variants() {
        let mut state = state_with_token();

        // 1. Official Neovim set vector (bare `nvim`, session path is just argv[2]).
        let nvim_set = b"pid=74877:time=1795543200:argv=bnZpbQ==,LVM=,L2hvbWUvdXNlci8ubG9jYWwvc3RhdGUvbnZpbS9zZXNzaW9ucy84ZjJjMWQudmlt:mac=9dbb99bfb856749a87563839d7ce9062818d78cf25909db93f309e0cd3b1909b";
        assert_eq!(
            state.process(nvim_set),
            Some(Osc7577Event::Report {
                pid: 74877,
                time: TEST_NOW,
                argv: vec![
                    "nvim".into(),
                    "-S".into(),
                    "/home/user/.local/state/nvim/sessions/8f2c1d.vim".into(),
                ],
                cwd: None,
            })
        );

        // 2. Official Neovim clear vector.
        let nvim_clear =
            b"pid=74877:time=1795543200:clear=1:mac=c30603369f98fef581a4098be889175b0c74f0641e49f8b25f4326cb38f97c93";
        assert_eq!(
            state.process(nvim_clear),
            Some(Osc7577Event::Clear {
                pid: 74877,
                time: TEST_NOW,
            })
        );

        // 3. Official lazygit vector with POSIX cwd is rejected under Windows path rules.
        let lazygit_posix = b"pid=74877:time=1795543200:argv=bGF6eWdpdA==:cwd=L2hvbWUvdXNlci9zcmMvcHJvamVjdA==:mac=35cb909805c380336efd3689a125acc774a9dec8422a1d21492ebec06ca758e1";
        assert_eq!(
            state.process(lazygit_posix),
            Some(Osc7577Event::Rejected {
                pid: 74877,
                time: TEST_NOW,
            })
        );

        // 4. Official resume-wrap vector.
        let wrapper = b"pid=74877:time=1795543200:argv=cmVzdW1lLXdyYXA=,OGYyYzFk:mac=763f93767053160d7b3910184088ebbc036ec885464f012aab2133328d533643";
        assert_eq!(
            state.process(wrapper),
            Some(Osc7577Event::Report {
                pid: 74877,
                time: TEST_NOW,
                argv: vec!["resume-wrap".into(), "8f2c1d".into()],
                cwd: None,
            })
        );

        // Windows absolute cwd variants (backslash, forward slash, UNC).
        for (payload, expected_cwd) in [
            (
                b"pid=74877:time=1795543200:argv=bGF6eWdpdA==:cwd=QzpcVXNlcnNcbWVccHJvamVjdA==:mac=e70659cf9a065a8dd9db4b693931761228120df07440d41c73d947609a8927b3".as_slice(),
                r"C:\Users\me\project",
            ),
            (
                b"pid=74877:time=1795543200:argv=bGF6eWdpdA==:cwd=QzovVXNlcnMvbWUvcHJvamVjdA==:mac=f4db69ad985ce5f7e470f6897279ad0c2054c9796a4458f84229f1fba04ee364",
                "C:/Users/me/project",
            ),
            (
                b"pid=74877:time=1795543200:argv=bGF6eWdpdA==:cwd=XFxzZXJ2ZXJcc2hhcmVccHJvamVjdA==:mac=b5357eb2ea6aa02c97b5067fb8e169d7e814489c5d642c94bc39e92886ca83ad",
                r"\\server\share\project",
            ),
        ] {
            assert_eq!(
                state.process(payload),
                Some(Osc7577Event::Report {
                    pid: 74877,
                    time: TEST_NOW,
                    argv: vec!["lazygit".into()],
                    cwd: Some(expected_cwd.into()),
                })
            );
        }
    }

    #[test]
    fn ignored_cases_produce_no_event_and_no_mutation() {
        let mut state = state_with_token();
        // Establish baseline accepted report at TEST_NOW.
        let baseline = sign(&format!(
            "pid=42:time={TEST_NOW}:argv={}",
            b64_encode(b"nvim")
        ));
        assert!(matches!(
            state.process(&baseline),
            Some(Osc7577Event::Report { pid: 42, .. })
        ));

        // `?` query body is reserved/ignored.
        assert_eq!(state.process(b"?"), None);
        // Wrong MAC.
        let wrong_mac = format!("pid=42:time={TEST_NOW}:clear=1:mac={}", "0".repeat(64));
        assert_eq!(state.process(wrong_mac.as_bytes()), None);
        // Uppercase MAC hex ignored.
        let upper_mac = format!(
            "pid=42:time={TEST_NOW}:clear=1:mac={}",
            hex_lower(&sha256_parts(&[
                format!("pid=42:time={TEST_NOW}:clear=1:").as_bytes(),
                TEST_TOKEN.as_bytes(),
            ]))
            .to_ascii_uppercase()
        );
        assert_eq!(state.process(upper_mac.as_bytes()), None);
        // Missing MAC.
        assert_eq!(
            state.process(format!("pid=42:time={TEST_NOW}:clear=1").as_bytes()),
            None
        );
        // MAC not last.
        let mut non_final = sign(&format!("pid=42:time={TEST_NOW}"));
        non_final.extend_from_slice(b":clear=1");
        assert_eq!(state.process(&non_final), None);
        // Missing time.
        assert_eq!(state.process(&sign("pid=42:clear=1")), None);
        // Stale and future timestamps outside ±60s.
        assert_eq!(
            state.process(&sign(&format!("pid=42:time={}:clear=1", TEST_NOW - 61))),
            None
        );
        assert_eq!(
            state.process(&sign(&format!("pid=42:time={}:clear=1", TEST_NOW + 61))),
            None
        );
        // Monotonic rollback for same pid.
        assert_eq!(
            state.process(&sign(&format!("pid=42:time={}:clear=1", TEST_NOW - 1))),
            None
        );
        // Boundary ±60s is allowed for a new pid.
        assert_eq!(
            state.process(&sign(&format!("pid=43:time={}:clear=1", TEST_NOW - 60))),
            Some(Osc7577Event::Clear {
                pid: 43,
                time: TEST_NOW - 60,
            })
        );
        // Missing token ignores even valid payloads.
        let mut no_token = Osc7577State::default();
        no_token.set_clock(test_clock);
        assert_eq!(no_token.process(&baseline), None);
    }

    #[test]
    fn post_mac_failures_emit_rejected_for_owner_pid() {
        let mut state = state_with_token();
        let mut reject = |body: &str| {
            assert_eq!(
                state.process(&sign(body)),
                Some(Osc7577Event::Rejected {
                    pid: 77,
                    time: TEST_NOW,
                }),
                "expected reject for body: {body}"
            );
        };

        // Relative / bad Windows argv[0].
        for bad_cmd in [
            "./run.sh",
            r".\run.ps1",
            r"\foo",
            "/foo",
            "C:foo",
            "/C:/Users/me",
            "-dash",
            "",
        ] {
            reject(&format!(
                "pid=77:time={TEST_NOW}:argv={}",
                b64_encode(bad_cmd.as_bytes())
            ));
        }
        // Relative / bad cwd.
        for bad_cwd in [
            "./dir",
            r"\foo",
            "/foo",
            "C:foo",
            "/C:/Users/me",
            r"\\server",
            r"\\server\",
        ] {
            reject(&format!(
                "pid=77:time={TEST_NOW}:argv={}:cwd={}",
                b64_encode(b"nvim"),
                b64_encode(bad_cwd.as_bytes())
            ));
        }
        // Mutually exclusive argv + clear, or neither.
        reject(&format!(
            "pid=77:time={TEST_NOW}:argv={}:clear=1",
            b64_encode(b"nvim")
        ));
        reject(&format!("pid=77:time={TEST_NOW}"));
        reject(&format!("pid=77:time={TEST_NOW}:clear=0"));
        // Unsupported need key.
        reject(&format!("pid=77:time={TEST_NOW}:clear=1:need=later"));
        reject(&format!("pid=77:time={TEST_NOW}:clear=1:need="));
        // Duplicate key.
        reject(&format!("pid=77:time={TEST_NOW}:clear=1:clear=1"));
        // Duplicate earlier mac key.
        reject(&format!("mac=abcd:pid=77:time={TEST_NOW}:clear=1"));
        // Malformed pair syntax.
        reject(&format!("pid=77:time={TEST_NOW}:clear=1:badpair"));
        // Invalid base64 / padding / non-zero pad bits (`YQ==` -> `YB==` has nonzero low pad bits).
        reject(&format!("pid=77:time={TEST_NOW}:argv=YB=="));
        reject(&format!("pid=77:time={TEST_NOW}:argv=a"));
        reject(&format!("pid=77:time={TEST_NOW}:argv=YQ="));
        reject(&format!("pid=77:time={TEST_NOW}:argv=bnZpbQ=a"));
        // Invalid UTF-8.
        reject(&format!(
            "pid=77:time={TEST_NOW}:argv={}",
            b64_encode(&[0xff, 0xfe])
        ));
        // Control chars: C0, DEL, C1.
        for ctrl in [
            b"\x00".as_slice(),
            b"\n",
            b"\x1f",
            b"\x7f",
            "\u{0085}".as_bytes(),
        ] {
            let mut arg = b"ok".to_vec();
            arg.extend_from_slice(ctrl);
            reject(&format!(
                "pid=77:time={TEST_NOW}:argv={},{}",
                b64_encode(b"nvim"),
                b64_encode(&arg)
            ));
        }

        // Unrepresentable pid has no owner to remove -> ignored.
        assert_eq!(
            state.process(&sign(&format!("pid=0:time={TEST_NOW}:clear=1"))),
            None
        );
        assert_eq!(
            state.process(&sign(&format!(
                "pid=999999999999999:time={TEST_NOW}:clear=1"
            ))),
            None
        );
    }

    #[test]
    fn unknown_keys_without_need_and_64_plus_args_succeed() {
        let mut state = state_with_token();
        let mut args = vec![b64_encode(b"tool")];
        // Include empty arg (allowed after index 0) and reach 70 elements (< 4096 bytes).
        args.push(String::new());
        for i in 2..70 {
            args.push(b64_encode(format!("a{i}").as_bytes()));
        }
        let body = format!(
            "pid=88:time={TEST_NOW}:future=xyz:need=pid,time,argv:argv={}",
            args.join(",")
        );
        let payload = sign(&body);
        assert!(payload.len() < 4096, "payload len was {}", payload.len());
        match state.process(&payload) {
            Some(Osc7577Event::Report { pid, argv, .. }) => {
                assert_eq!(pid, 88);
                assert_eq!(argv.len(), 70);
                assert_eq!(argv[0], "tool");
                assert_eq!(argv[1], "");
                assert_eq!(argv[69], "a69");
            }
            other => panic!("expected accepted report, got {other:?}"),
        }
    }

    #[test]
    fn oversized_sequence_is_ignored_and_vt_resets_preserve_osc7577_state() {
        let mut parser = TerminalParser::default();
        let mut screen = Screen::new(4, 80);
        parser.set_osc7577_token(harbor_pty::Osc7577Token::new(TEST_TOKEN.to_owned()));
        parser.osc7577.set_clock(test_clock);

        // Oversized (> 4096 bytes) OSC 7577 sequence is dropped by harbor-parser before dispatch.
        let mut big = Vec::from(b"\x1b]7577;".as_slice());
        big.extend(std::iter::repeat_n(b'a', 4100));
        big.extend_from_slice(b"\x07");
        parser.put_bytes(&mut screen, &big);
        assert!(parser.drain_output_events().is_empty());

        // Accept one valid report through the streaming parser.
        let ok = sign(&format!(
            "pid=99:time={TEST_NOW}:argv={}",
            b64_encode(b"nvim")
        ));
        let mut stream = Vec::from(b"\x1b]7577;".as_slice());
        stream.extend_from_slice(&ok);
        stream.extend_from_slice(b"\x1b\\");
        parser.put_bytes(&mut screen, &stream);
        assert_eq!(
            parser.drain_output_events(),
            vec![TerminalOutputEvent::ProgramResume(Osc7577Event::Report {
                pid: 99,
                time: TEST_NOW,
                argv: vec!["nvim".into()],
                cwd: None,
            })]
        );

        // RIS, DECSTR, alt-screen swap, erase, OSC 133, and parser.reset() do not discard token
        // or monotonic record state, and never emit an OSC 7577 clear event.
        for seq in [
            b"\x1bc".as_slice(),
            b"\x1b[!p",
            b"\x1b[?1049h",
            b"\x1b[2J",
            b"\x1b[?1049l",
            b"\x1b[3J",
            b"\x1b]133;D;0\x07",
        ] {
            let _ = parser.put_bytes(&mut screen, seq);
        }
        assert!(
            !parser
                .drain_output_events()
                .iter()
                .any(|e| matches!(e, TerminalOutputEvent::ProgramResume(_)))
        );
        parser.reset();
        assert!(parser.drain_output_events().is_empty());

        // Rollback for pid=99 is STILL ignored because monotonic state survived resets.
        let rollback = sign(&format!("pid=99:time={}:clear=1", TEST_NOW - 1));
        let mut rb_stream = Vec::from(b"\x1b]7577;".as_slice());
        rb_stream.extend_from_slice(&rollback);
        rb_stream.extend_from_slice(b"\x07");
        parser.put_bytes(&mut screen, &rb_stream);
        assert!(parser.drain_output_events().is_empty());

        // Token survived resets, so a newer report still succeeds.
        let next = sign(&format!("pid=99:time={}:clear=1", TEST_NOW + 1));
        let mut next_stream = Vec::from(b"\x1b]7577;".as_slice());
        next_stream.extend_from_slice(&next);
        next_stream.extend_from_slice(b"\x07");
        parser.put_bytes(&mut screen, &next_stream);
        assert_eq!(
            parser.drain_output_events(),
            vec![TerminalOutputEvent::ProgramResume(Osc7577Event::Clear {
                pid: 99,
                time: TEST_NOW + 1,
            })]
        );
    }

    #[test]
    fn debug_redacts_token_argv_and_cwd() {
        let state = state_with_token();
        let state_dbg = format!("{state:?}");
        assert!(!state_dbg.contains(TEST_TOKEN));
        assert!(state_dbg.contains("has_token: true"));

        let event = Osc7577Event::Report {
            pid: 1,
            time: TEST_NOW,
            argv: vec!["tool".into(), "--secret=xyz".into()],
            cwd: Some(r"C:\private\dir".into()),
        };
        let event_dbg = format!("{event:?}");
        assert!(!event_dbg.contains("--secret=xyz"));
        assert!(!event_dbg.contains(r"C:\private\dir"));
        assert!(event_dbg.contains("arg_count: 2"));
        assert!(event_dbg.contains("has_cwd: true"));
    }
}
