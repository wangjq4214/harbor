use std::mem::size_of;

use ::windows::Win32::Foundation::HANDLE;
use anyhow::{Context as _, ensure};

use super::handle::OwnedHandle;

const TOKEN_QUERY: u32 = 0x0008;
const TOKEN_USER_CLASS: u32 = 1;
const TOKEN_ELEVATION_CLASS: u32 = 20;

#[repr(C)]
struct TokenElevation {
    token_is_elevated: u32,
}

#[repr(C)]
#[allow(dead_code)]
struct SidAndAttributes {
    sid: *mut core::ffi::c_void,
    attributes: u32,
}

#[repr(C)]
struct TokenUser {
    user: SidAndAttributes,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut core::ffi::c_void;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(
        process_handle: *mut core::ffi::c_void,
        desired_access: u32,
        token_handle: *mut *mut core::ffi::c_void,
    ) -> i32;
    fn GetTokenInformation(
        token_handle: *mut core::ffi::c_void,
        token_information_class: u32,
        token_information: *mut core::ffi::c_void,
        token_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

fn open_current_process_token() -> anyhow::Result<OwnedHandle> {
    let mut token = std::ptr::null_mut();
    // SAFETY: `GetCurrentProcess()` returns a pseudo-handle valid for the calling process.
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) != 0 };
    if !ok || token.is_null() {
        return Err(::windows::core::Error::from_thread()).context("OpenProcessToken failed");
    }
    Ok(OwnedHandle::new(HANDLE(token)))
}

pub(crate) fn is_current_process_elevated() -> bool {
    let Ok(token) = open_current_process_token() else {
        return true;
    };
    let mut elevation = TokenElevation {
        token_is_elevated: 0,
    };
    let mut return_length = 0_u32;
    // SAFETY: `elevation` is a valid stack buffer matching `TOKEN_ELEVATION`.
    let ok = unsafe {
        GetTokenInformation(
            token.handle().0,
            TOKEN_ELEVATION_CLASS,
            (&raw mut elevation).cast(),
            size_of::<TokenElevation>() as u32,
            &mut return_length,
        ) != 0
    };
    if !ok {
        return true;
    }
    elevation.token_is_elevated != 0
}

pub(crate) fn current_user_sid_string() -> anyhow::Result<String> {
    let token = open_current_process_token()?;
    let mut required = 0_u32;
    // First call queries the required buffer size.
    unsafe {
        GetTokenInformation(
            token.handle().0,
            TOKEN_USER_CLASS,
            std::ptr::null_mut(),
            0,
            &mut required,
        );
    }
    ensure!(
        required as usize >= size_of::<TokenUser>(),
        "GetTokenInformation(TokenUser) returned invalid size {required}"
    );
    let words = (required as usize).div_ceil(size_of::<usize>());
    let mut buffer = vec![0_usize; words];
    let ok = unsafe {
        GetTokenInformation(
            token.handle().0,
            TOKEN_USER_CLASS,
            buffer.as_mut_ptr().cast(),
            required,
            &mut required,
        ) != 0
    };
    if !ok {
        return Err(::windows::core::Error::from_thread())
            .context("GetTokenInformation(TokenUser) failed");
    }
    // SAFETY: `buffer` is aligned to `usize` and holds at least `size_of::<TokenUser>()` bytes.
    let token_user = unsafe { &*(buffer.as_ptr().cast::<TokenUser>()) };
    ensure!(
        !token_user.user.sid.is_null(),
        "TokenUser SID pointer was null"
    );
    let buf_start = buffer.as_ptr() as usize;
    let buf_end = buf_start + words * size_of::<usize>();
    let sid_addr = token_user.user.sid as usize;
    ensure!(
        sid_addr >= buf_start && sid_addr + 8 <= buf_end,
        "TokenUser SID pointer outside buffer bounds"
    );
    let sid_bytes_len = buf_end - sid_addr;
    // SAFETY: Bounded within the owned `buffer` allocation returned by `GetTokenInformation`.
    let sid_bytes =
        unsafe { std::slice::from_raw_parts(token_user.user.sid.cast::<u8>(), sid_bytes_len) };
    format_windows_sid(sid_bytes)
}

pub(super) fn format_windows_sid(sid: &[u8]) -> anyhow::Result<String> {
    ensure!(sid.len() >= 8, "SID shorter than 8-byte header");
    let revision = sid[0];
    let sub_count = sid[1] as usize;
    ensure!(
        sub_count <= 15,
        "SID sub-authority count {sub_count} out of range"
    );
    let expected_len = 8 + sub_count * 4;
    ensure!(sid.len() >= expected_len, "SID buffer truncated");

    let mut auth = 0_u64;
    for &byte in &sid[2..8] {
        auth = (auth << 8) | u64::from(byte);
    }
    let mut out = if auth <= u64::from(u32::MAX) {
        format!("S-{revision}-{auth}")
    } else {
        format!("S-{revision}-0x{auth:012x}")
    };
    for i in 0..sub_count {
        let start = 8 + i * 4;
        let sub = u32::from_le_bytes(sid[start..start + 4].try_into().unwrap());
        out.push('-');
        out.push_str(&sub.to_string());
    }
    Ok(out)
}
