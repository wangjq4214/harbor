//! Windows detached child process spawning with Job Object breakaway fallback.

use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};

/// `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP`.
///
/// Deliberately omits `DETACHED_PROCESS` because MSDN documents it as mutually
/// exclusive with `CREATE_NO_WINDOW`.
pub const DETACHED_CREATION_FLAGS: u32 = 0x0800_0000 | 0x0000_0200;

/// `CREATE_BREAKAWAY_FROM_JOB`.
pub const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

/// Win32 `ERROR_ACCESS_DENIED`, returned when a parent Job Object disallows breakaway.
const ERROR_ACCESS_DENIED: i32 = 5;

/// Spawns `cmd` detached from the caller's console/process group and with null stdio.
///
/// Attempts `CREATE_BREAKAWAY_FROM_JOB` first so a resident daemon survives parent
/// Job Object teardown. If Windows rejects breakaway with `ERROR_ACCESS_DENIED`,
/// retries once without `CREATE_BREAKAWAY_FROM_JOB`. Any other error is returned
/// immediately.
pub fn spawn_detached_with_breakaway_fallback(cmd: &mut Command) -> std::io::Result<Child> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    spawn_with_breakaway_fallback_using(|flags| {
        cmd.creation_flags(flags);
        cmd.spawn()
    })
}

fn spawn_with_breakaway_fallback_using<T>(
    mut try_spawn: impl FnMut(u32) -> std::io::Result<T>,
) -> std::io::Result<T> {
    match try_spawn(DETACHED_CREATION_FLAGS | CREATE_BREAKAWAY_FROM_JOB) {
        Ok(child) => Ok(child),
        Err(err) if err.raw_os_error() == Some(ERROR_ACCESS_DENIED) => {
            try_spawn(DETACHED_CREATION_FLAGS)
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breakaway_succeeds_on_first_attempt() {
        let mut attempts = Vec::new();
        let result = spawn_with_breakaway_fallback_using(|flags| {
            attempts.push(flags);
            Ok("spawned")
        });
        assert_eq!(result.unwrap(), "spawned");
        assert_eq!(
            attempts,
            vec![DETACHED_CREATION_FLAGS | CREATE_BREAKAWAY_FROM_JOB]
        );
    }

    #[test]
    fn access_denied_falls_back_without_breakaway() {
        let mut attempts = Vec::new();
        let result = spawn_with_breakaway_fallback_using(|flags| {
            attempts.push(flags);
            if flags & CREATE_BREAKAWAY_FROM_JOB != 0 {
                Err(std::io::Error::from_raw_os_error(ERROR_ACCESS_DENIED))
            } else {
                Ok("fallback")
            }
        });
        assert_eq!(result.unwrap(), "fallback");
        assert_eq!(
            attempts,
            vec![
                DETACHED_CREATION_FLAGS | CREATE_BREAKAWAY_FROM_JOB,
                DETACHED_CREATION_FLAGS,
            ]
        );
    }

    #[test]
    fn non_access_denied_error_does_not_retry() {
        const ERROR_FILE_NOT_FOUND: i32 = 2;
        let mut attempts = Vec::new();
        let err = spawn_with_breakaway_fallback_using::<()>(|flags| {
            attempts.push(flags);
            Err(std::io::Error::from_raw_os_error(ERROR_FILE_NOT_FOUND))
        })
        .expect_err("expected immediate error");
        assert_eq!(err.raw_os_error(), Some(ERROR_FILE_NOT_FOUND));
        assert_eq!(
            attempts,
            vec![DETACHED_CREATION_FLAGS | CREATE_BREAKAWAY_FROM_JOB]
        );
    }
}
