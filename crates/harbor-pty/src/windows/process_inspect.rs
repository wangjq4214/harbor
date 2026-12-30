use std::mem::size_of;

use ::windows::Win32::{
    Foundation::{ERROR_MORE_DATA, HANDLE, WAIT_TIMEOUT},
    System::{
        JobObjects::{JobObjectBasicProcessIdList, QueryInformationJobObject},
        Threading::{PROCESS_NAME_WIN32, QueryFullProcessImageNameW, WaitForSingleObject},
    },
};

use super::handle::OwnedHandle;

const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const PROCESS_VM_READ: u32 = 0x0010;
const PROCESS_BASIC_INFORMATION_CLASS: u32 = 0;

#[repr(C)]
#[derive(Default)]
struct FileTime {
    low_date_time: u32,
    high_date_time: u32,
}

impl FileTime {
    fn as_u64(&self) -> u64 {
        ((self.high_date_time as u64) << 32) | (self.low_date_time as u64)
    }
}

#[repr(C)]
#[allow(dead_code)]
pub(super) struct ProcessBasicInformation {
    pub(super) exit_status: i32,
    pub(super) peb_base_address: usize,
    pub(super) affinity_mask: usize,
    pub(super) base_priority: i32,
    pub(super) unique_process_id: usize,
    pub(super) inherited_from_unique_process_id: usize,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(
        desired_access: u32,
        inherit_handle: i32,
        process_id: u32,
    ) -> *mut core::ffi::c_void;
    fn IsProcessInJob(
        process_handle: *mut core::ffi::c_void,
        job_handle: *mut core::ffi::c_void,
        result: *mut i32,
    ) -> i32;
    fn GetProcessTimes(
        process_handle: *mut core::ffi::c_void,
        creation_time: *mut FileTime,
        exit_time: *mut FileTime,
        kernel_time: *mut FileTime,
        user_time: *mut FileTime,
    ) -> i32;
    fn ReadProcessMemory(
        process_handle: *mut core::ffi::c_void,
        base_address: *const core::ffi::c_void,
        buffer: *mut core::ffi::c_void,
        size: usize,
        bytes_read: *mut usize,
    ) -> i32;
    fn IsWow64Process(process_handle: *mut core::ffi::c_void, wow64_process: *mut i32) -> i32;
    fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> *mut core::ffi::c_void;
    fn Process32FirstW(h_snapshot: *mut core::ffi::c_void, lppe: *mut ProcessEntry32W) -> i32;
    fn Process32NextW(h_snapshot: *mut core::ffi::c_void, lppe: *mut ProcessEntry32W) -> i32;
}

const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
const INVALID_SNAPSHOT_HANDLE: isize = -1;

#[repr(C)]
struct ProcessEntry32W {
    dw_size: u32,
    cnt_usage: u32,
    th32_process_id: u32,
    th32_default_heap_id: usize,
    th32_module_id: u32,
    cnt_threads: u32,
    th32_parent_process_id: u32,
    pc_pri_class_base: i32,
    dw_flags: u32,
    sz_exe_file: [u16; 260],
}

impl Default for ProcessEntry32W {
    fn default() -> Self {
        Self {
            dw_size: size_of::<Self>() as u32,
            cnt_usage: 0,
            th32_process_id: 0,
            th32_default_heap_id: 0,
            th32_module_id: 0,
            cnt_threads: 0,
            th32_parent_process_id: 0,
            pc_pri_class_base: 0,
            dw_flags: 0,
            sz_exe_file: [0; 260],
        }
    }
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        process_handle: *mut core::ffi::c_void,
        process_information_class: u32,
        process_information: *mut core::ffi::c_void,
        process_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

pub(super) fn open_process_for_inspection(pid: u32) -> Option<(OwnedHandle, bool)> {
    if pid == 0 {
        return None;
    }
    // SAFETY: `OpenProcess` takes plain integer arguments and returns null on failure.
    let full = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid) };
    if !full.is_null() {
        return Some((OwnedHandle::new(HANDLE(full)), true));
    }
    open_process_limited(pid).map(|handle| (handle, false))
}

fn open_process_limited(pid: u32) -> Option<OwnedHandle> {
    if pid == 0 {
        return None;
    }
    // SAFETY: `OpenProcess` takes plain integer arguments and returns null on failure.
    let limited = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    (!limited.is_null()).then(|| OwnedHandle::new(HANDLE(limited)))
}

pub(super) const MAX_JOB_ANCESTOR_HOPS: usize = 32;

pub(super) struct AncestorProbe {
    pub(super) in_job: bool,
    pub(super) start_time_100ns: u64,
    pub(super) parent_pid: Option<u32>,
}

/// Walks a bounded parent chain with monotonic creation-time checks to guard against PID reuse.
pub(super) fn is_verified_descendant_of_job_with(
    start_pid: u32,
    first_parent_pid: Option<u32>,
    start_time_100ns: u64,
    mut probe: impl FnMut(u32) -> Option<AncestorProbe>,
) -> bool {
    let mut visited = Vec::with_capacity(8);
    visited.push(start_pid);
    let mut child_start = start_time_100ns;
    let mut current = first_parent_pid;

    for _ in 0..MAX_JOB_ANCESTOR_HOPS {
        let Some(ancestor_pid) = current else {
            return false;
        };
        if ancestor_pid == 0 || visited.contains(&ancestor_pid) {
            return false;
        }
        visited.push(ancestor_pid);

        let Some(info) = probe(ancestor_pid) else {
            return false;
        };
        // Reject reused PIDs: an ancestor cannot have been created after its child.
        if info.start_time_100ns > child_start {
            return false;
        }
        if info.in_job {
            return true;
        }
        child_start = info.start_time_100ns;
        current = info.parent_pid;
    }
    false
}

/// MSIX/Store shells (such as `WindowsApps\pwsh.exe`) break non-packaged children out of nested
/// Job Objects via Desktop App Breakaway. Walking the parent chain with monotonic creation times
/// verifies ownership without weakening PID-reuse or cross-session isolation.
fn is_verified_descendant_of_job(
    job: HANDLE,
    start_pid: u32,
    first_parent_pid: Option<u32>,
    start_time_100ns: u64,
) -> bool {
    is_verified_descendant_of_job_with(
        start_pid,
        first_parent_pid,
        start_time_100ns,
        |ancestor_pid| {
            let handle = open_process_limited(ancestor_pid)?;
            let ancestor_start = process_start_time_100ns(handle.handle())?;
            let in_job = is_process_in_job(handle.handle(), job);
            let parent_pid = query_process_basic_info(handle.handle())
                .and_then(|info| u32::try_from(info.inherited_from_unique_process_id).ok())
                .filter(|&ppid| ppid != 0);
            Some(AncestorProbe {
                in_job,
                start_time_100ns: ancestor_start,
                parent_pid,
            })
        },
    )
}

fn is_process_in_job(process: HANDLE, job: HANDLE) -> bool {
    let mut in_job = 0_i32;
    // SAFETY: Both handles are live for the duration of the call; `in_job` is valid for writes.
    unsafe { IsProcessInJob(process.0, job.0, &mut in_job) != 0 && in_job != 0 }
}

pub(super) fn process_start_time_100ns(process: HANDLE) -> Option<u64> {
    let mut creation = FileTime::default();
    let mut exit = FileTime::default();
    let mut kernel = FileTime::default();
    let mut user = FileTime::default();
    // SAFETY: All output pointers refer to live stack `FileTime` values.
    let ok = unsafe {
        GetProcessTimes(process.0, &mut creation, &mut exit, &mut kernel, &mut user) != 0
    };
    ok.then_some(creation.as_u64())
}

pub(super) fn query_process_basic_info(process: HANDLE) -> Option<ProcessBasicInformation> {
    let mut info = ProcessBasicInformation {
        exit_status: 0,
        peb_base_address: 0,
        affinity_mask: 0,
        base_priority: 0,
        unique_process_id: 0,
        inherited_from_unique_process_id: 0,
    };
    let mut return_length = 0_u32;
    // SAFETY: `info` has the exact Windows `PROCESS_BASIC_INFORMATION` layout for this arch.
    let status = unsafe {
        NtQueryInformationProcess(
            process.0,
            PROCESS_BASIC_INFORMATION_CLASS,
            (&raw mut info).cast(),
            size_of::<ProcessBasicInformation>() as u32,
            &mut return_length,
        )
    };
    (status >= 0).then_some(info)
}

pub(super) fn inspect_job_process_in(job: HANDLE, pid: u32) -> Option<crate::ProcessSnapshot> {
    let (process, has_vm_read) = open_process_for_inspection(pid)?;
    let start_time_100ns = process_start_time_100ns(process.handle())?;
    let basic_info = query_process_basic_info(process.handle());
    let parent_pid = basic_info
        .as_ref()
        .and_then(|info| u32::try_from(info.inherited_from_unique_process_id).ok())
        .filter(|&ppid| ppid != 0);
    if !is_process_in_job(process.handle(), job)
        && !is_verified_descendant_of_job(job, pid, parent_pid, start_time_100ns)
    {
        return None;
    }
    let cwd = if has_vm_read {
        basic_info
            .as_ref()
            .and_then(|info| read_process_cwd(process.handle(), info.peb_base_address))
    } else {
        None
    };
    Some(crate::ProcessSnapshot {
        pid,
        parent_pid,
        start_time_100ns,
        cwd,
    })
}

pub(super) fn snapshot_process_tree() -> Vec<(u32, u32, String)> {
    // SAFETY: Toolhelp snapshot returns INVALID_HANDLE_VALUE (-1) on failure; valid handle is owned and closed on drop.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw.is_null() || raw as isize == INVALID_SNAPSHOT_HANDLE {
        return Vec::new();
    }
    let _snapshot = OwnedHandle::new(HANDLE(raw));
    let mut entry = ProcessEntry32W::default();
    let mut out = Vec::new();
    // SAFETY: `entry.dw_size` is initialized to `size_of::<ProcessEntry32W>()`.
    let mut ok = unsafe { Process32FirstW(raw, &mut entry) };
    while ok != 0 {
        let len = entry
            .sz_exe_file
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.sz_exe_file.len());
        let name = String::from_utf16_lossy(&entry.sz_exe_file[..len]);
        if entry.th32_process_id != 0 {
            out.push((entry.th32_process_id, entry.th32_parent_process_id, name));
        }
        ok = unsafe { Process32NextW(raw, &mut entry) };
    }
    out
}

/// Expands `seed_pids` (each `(pid, start_time_100ns, exe_name)`) with verified live descendants
/// from `snapshot`, rejecting PID reuse (`child_start < parent_start`) and cycles.
/// Returns executable basenames ordered newest-first by `(start_time_100ns, pid)` descending.
pub(super) fn collect_verified_descendant_names(
    seeds: &[(u32, u64, String)],
    snapshot: &[(u32, u32, String)],
    mut probe_start_time: impl FnMut(u32) -> Option<u64>,
) -> Vec<String> {
    use std::collections::{HashMap, HashSet, VecDeque};

    const MAX_PROCESSES: usize = 256;
    let mut children_by_parent: HashMap<u32, Vec<(u32, &str)>> = HashMap::new();
    for (pid, ppid, name) in snapshot {
        if *pid != 0 && *ppid != 0 {
            children_by_parent
                .entry(*ppid)
                .or_default()
                .push((*pid, name.as_str()));
        }
    }

    let mut visited: HashSet<u32> = HashSet::new();
    let mut queue: VecDeque<(u32, u64)> = VecDeque::new();
    let mut results: Vec<(u64, u32, String)> = Vec::new();

    for (pid, start_time, name) in seeds {
        if *pid == 0 || !visited.insert(*pid) {
            continue;
        }
        results.push((*start_time, *pid, name.clone()));
        queue.push_back((*pid, *start_time));
    }

    while let Some((parent_pid, parent_start)) = queue.pop_front() {
        if results.len() >= MAX_PROCESSES {
            break;
        }
        let Some(children) = children_by_parent.get(&parent_pid) else {
            continue;
        };
        for &(child_pid, child_name) in children {
            if results.len() >= MAX_PROCESSES {
                break;
            }
            if !visited.insert(child_pid) {
                continue;
            }
            let Some(child_start) = probe_start_time(child_pid) else {
                continue;
            };
            // Reject reused PIDs whose process started before the claimed parent.
            if child_start < parent_start {
                continue;
            }
            results.push((child_start, child_pid, child_name.to_owned()));
            queue.push_back((child_pid, child_start));
        }
    }

    results.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    results.into_iter().map(|(_, _, name)| name).collect()
}

pub(super) fn live_job_process_names_in(job: HANDLE, root_pid: u32) -> Vec<String> {
    use std::collections::HashSet;

    const MAX_PIDS: usize = 256;
    const HEADER_WORDS: usize = 1; // Two u32 fields packed into one 64-bit word (or 2 on 32-bit).
    let header_bytes = size_of::<u32>() * 2;
    let align_offset = header_bytes.next_multiple_of(size_of::<usize>());
    let header_usize_words = align_offset / size_of::<usize>();
    debug_assert!(header_usize_words >= HEADER_WORDS);

    let mut cap_pids = 32usize;
    let mut seed_pids = loop {
        let mut buf = vec![0usize; header_usize_words + cap_pids];
        let byte_len = (buf.len() * size_of::<usize>()) as u32;
        let res = unsafe {
            QueryInformationJobObject(
                Some(job),
                JobObjectBasicProcessIdList,
                buf.as_mut_ptr().cast(),
                byte_len,
                None,
            )
        };
        let header_ptr = buf.as_ptr().cast::<u32>();
        let assigned = unsafe { *header_ptr } as usize;
        let in_list = unsafe { *header_ptr.add(1) } as usize;
        if let Err(err) = res {
            if err.code() == ERROR_MORE_DATA.to_hresult() && cap_pids < MAX_PIDS {
                cap_pids = assigned.clamp(cap_pids * 2, MAX_PIDS);
                continue;
            }
            if in_list == 0 {
                break Vec::new();
            }
        }
        let count = in_list.min(cap_pids);
        break buf[header_usize_words..header_usize_words + count]
            .iter()
            .filter_map(|&raw| u32::try_from(raw).ok().filter(|&pid| pid != 0))
            .collect::<Vec<_>>();
    };

    if root_pid != 0 && !seed_pids.contains(&root_pid) {
        seed_pids.push(root_pid);
    }

    let snapshot = snapshot_process_tree();
    let mut seen = HashSet::new();
    let mut seeds: Vec<(u32, u64, String)> = Vec::with_capacity(seed_pids.len());
    for pid in seed_pids {
        if !seen.insert(pid) {
            continue;
        }
        let Some(handle) = open_process_limited(pid) else {
            continue;
        };
        let Some(start_time) = process_start_time_100ns(handle.handle()) else {
            continue;
        };
        let name = query_process_image_basename(handle.handle()).or_else(|| {
            snapshot
                .iter()
                .find(|(snap_pid, _, _)| *snap_pid == pid)
                .map(|(_, _, n)| n.clone())
        });
        let Some(name) = name else {
            continue;
        };
        seeds.push((pid, start_time, name));
    }

    collect_verified_descendant_names(&seeds, &snapshot, |pid| {
        let handle = open_process_limited(pid)?;
        process_start_time_100ns(handle.handle())
    })
}

fn query_process_image_basename(process: HANDLE) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            ::windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    if ok.is_err() || len == 0 {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    let base = full
        .rsplit(['\\', '/'])
        .find(|part| !part.is_empty())
        .unwrap_or(&full);
    Some(base.to_owned())
}

fn read_remote_bytes(process: HANDLE, address: usize, buf: &mut [u8]) -> bool {
    if address == 0 || buf.is_empty() {
        return false;
    }
    let mut read = 0_usize;
    // SAFETY: `buf` is valid for writes of `buf.len()` bytes.
    unsafe {
        ReadProcessMemory(
            process.0,
            address as *const core::ffi::c_void,
            buf.as_mut_ptr().cast(),
            buf.len(),
            &mut read,
        ) != 0
            && read == buf.len()
    }
}

pub(super) fn read_process_cwd(process: HANDLE, peb_address: usize) -> Option<std::path::PathBuf> {
    if peb_address == 0 || !cfg!(target_pointer_width = "64") {
        return None;
    }
    let mut is_wow64 = 0_i32;
    // SAFETY: `process` is a valid process handle and `is_wow64` is a valid stack slot.
    if unsafe { IsWow64Process(process.0, &mut is_wow64) } == 0 || is_wow64 != 0 {
        return None;
    }

    // 64-bit Windows PEB.ProcessParameters is at offset 0x20.
    const PEB_PROCESS_PARAMETERS_OFFSET: usize = 0x20;
    // 64-bit RTL_USER_PROCESS_PARAMETERS.CurrentDirectory.DosPath (UNICODE_STRING) is at 0x38.
    const PARAMS_CURRENT_DIR_DOS_PATH_OFFSET: usize = 0x38;

    let mut params_ptr_bytes = [0_u8; 8];
    if !read_remote_bytes(
        process,
        peb_address.checked_add(PEB_PROCESS_PARAMETERS_OFFSET)?,
        &mut params_ptr_bytes,
    ) {
        return None;
    }
    let params_ptr = u64::from_ne_bytes(params_ptr_bytes) as usize;
    if params_ptr == 0 {
        return None;
    }

    // UNICODE_STRING (64-bit): Length (u16), MaximumLength (u16), 4-byte pad, Buffer (u64).
    let mut unicode_str_bytes = [0_u8; 16];
    if !read_remote_bytes(
        process,
        params_ptr.checked_add(PARAMS_CURRENT_DIR_DOS_PATH_OFFSET)?,
        &mut unicode_str_bytes,
    ) {
        return None;
    }
    let byte_len = u16::from_ne_bytes([unicode_str_bytes[0], unicode_str_bytes[1]]) as usize;
    let buffer_ptr = u64::from_ne_bytes(unicode_str_bytes[8..16].try_into().ok()?) as usize;
    if byte_len == 0 || !byte_len.is_multiple_of(2) || buffer_ptr == 0 {
        return None;
    }

    let mut raw_utf16 = vec![0_u8; byte_len];
    if !read_remote_bytes(process, buffer_ptr, &mut raw_utf16) {
        return None;
    }
    let units: Vec<u16> = raw_utf16
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&chunk| u16::from_ne_bytes(chunk))
        .collect();
    let mut text = String::from_utf16(&units).ok()?;
    while text.ends_with('\0') {
        text.pop();
    }
    if text.is_empty() {
        return None;
    }
    // Strip non-root trailing backslash to match std::env::current_dir() formatting.
    let bytes = text.as_bytes();
    if bytes.len() > 3 && bytes[1] == b':' && bytes.ends_with(b"\\") {
        text.pop();
    }
    Some(std::path::PathBuf::from(text))
}

pub(crate) fn is_process_alive_with_start_time(pid: u32, expected_start_time_100ns: u64) -> bool {
    const SYNCHRONIZE: u32 = 0x0010_0000;
    if pid == 0 {
        return false;
    }
    // SAFETY: `OpenProcess` takes plain integer arguments and returns null on failure.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid) };
    if raw.is_null() {
        return false;
    }
    let process = OwnedHandle::new(HANDLE(raw));
    // SAFETY: Handle has `SYNCHRONIZE` and `PROCESS_QUERY_LIMITED_INFORMATION`.
    let alive = unsafe { WaitForSingleObject(process.handle(), 0) == WAIT_TIMEOUT };
    alive && process_start_time_100ns(process.handle()) == Some(expected_start_time_100ns)
}
