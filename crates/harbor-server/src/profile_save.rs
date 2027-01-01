//! Host capture and conflict-safe selected-file persistence for Quick Save (ADR 0110).
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use harbor_config::{
    ProjectEnvironment, ProjectRecipe, SessionProfile, SettingsLoad, ShellSettings,
};
use harbor_ipc::protocol::{QuickSaveDraftDto, SessionIdDto};

pub(crate) fn capture_recipe_with_resume(
    session_id: SessionIdDto,
    provenance: &harbor_pty::LaunchProvenance,
    project: Option<ProjectRecipe>,
    resume_record: Option<&crate::resume_state::PersistedResumeRecord>,
) -> Result<QuickSaveDraftDto, &'static str> {
    let mut project = project.filter(|recipe| {
        !matches!(recipe.environment, ProjectEnvironment::LocalPwsh)
            || harbor_pty::inspect_local_directory(PathBuf::from(&recipe.directory)).is_some()
    });
    if let Some(record) = resume_record
        && project.as_ref().is_none_or(|p| p.agent.is_none())
    {
        project = prefill_project_from_osc7577(project, record);
    }
    let program = provenance
        .program
        .to_str()
        .ok_or("Source program is not Unicode")?
        .to_owned();
    Ok(QuickSaveDraftDto {
        session_id,
        project,
        launch: ShellSettings {
            program: Some(program),
            args: provenance.args.clone(),
            directory: None, // Initial cwd and OSC 7 are not save-time evidence.
            environment: provenance.configured_environment.clone(),
            integration: true,
            exit_behavior: harbor_config::ExitBehavior::Close,
        },
    })
}

fn prefill_project_from_osc7577(
    existing: Option<ProjectRecipe>,
    record: &crate::resume_state::PersistedResumeRecord,
) -> Option<ProjectRecipe> {
    let raw_program = record.argv.first()?;
    let basename = raw_program
        .rsplit(['\\', '/'])
        .find(|part| !part.is_empty())
        .unwrap_or(raw_program);
    let normalized = basename
        .strip_suffix(".exe")
        .or_else(|| basename.strip_suffix(".EXE"))
        .unwrap_or(basename)
        .to_ascii_lowercase();
    if !harbor_config::AgentInvocation::supported(&normalized) {
        return existing;
    }
    let directory = existing.as_ref().map(|p| p.directory.clone()).or_else(|| {
        record
            .report_cwd
            .as_deref()
            .or(record.os_cwd.as_deref())
            .filter(|dir| harbor_pty::inspect_local_directory(PathBuf::from(dir)).is_some())
            .map(str::to_owned)
    })?;
    let environment = existing
        .map(|p| p.environment)
        .unwrap_or(ProjectEnvironment::LocalPwsh);
    let invocation = harbor_config::AgentInvocation {
        program: normalized,
        args: record.argv[1..].to_vec(),
    };
    if !invocation.valid() {
        return None;
    }
    Some(ProjectRecipe {
        environment,
        directory,
        agent: Some(invocation),
    })
}

/// Conflict-safe, comment-preserving configuration write transaction.
/// Contains confidential file contents: intentionally no `Debug` implementation.
pub(crate) struct SaveTransaction {
    path: PathBuf,
    original: Option<Vec<u8>>,
    committed: Option<(SessionProfile, Vec<u8>)>,
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, String> {
    reject_link(path)?;
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("Could not read selected configuration".into()),
    }
}

impl SaveTransaction {
    pub(crate) fn begin(path: PathBuf) -> Result<Self, String> {
        if !path.is_absolute() {
            return Err("Selected configuration path must be absolute".into());
        }
        let original = read_optional(&path)?;
        Ok(Self {
            path,
            original,
            committed: None,
        })
    }

    pub(crate) fn refresh(&mut self) -> Result<(), String> {
        if self.committed.is_some() {
            return Ok(());
        }
        self.original = read_optional(&self.path)?;
        Ok(())
    }

    pub(crate) fn commit(&mut self, profile: &SessionProfile) -> Result<SettingsLoad, String> {
        self.commit_with(profile, |_| Ok(()))
    }

    fn commit_with(
        &mut self,
        profile: &SessionProfile,
        before_replace: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<SettingsLoad, String> {
        if let Some((saved, bytes)) = &self.committed {
            if saved != profile {
                return Err("Preset is already on disk; retry its publication or cancel before saving another name".into());
            }
            if read_optional(&self.path)?.as_ref() != Some(bytes) {
                return Err("Preset was saved, but configuration changed before publication; reload and inspect the file".into());
            }
            let source =
                std::str::from_utf8(bytes).map_err(|_| "Invalid configuration encoding")?;
            return harbor_config::candidate_from_source(&self.path, source)
                .map_err(|_| "Saved configuration is no longer valid".into());
        }
        if read_optional(&self.path)? != self.original {
            return Err("Configuration changed externally. Return to edit, then review and retry; no file was overwritten".into());
        }
        let source = std::str::from_utf8(self.original.as_deref().unwrap_or_default())
            .map_err(|_| "Configuration is not UTF-8")?;
        let (text, loaded) =
            harbor_config::append_profile(&self.path, source, profile).map_err(str::to_owned)?;
        if fs::metadata(&self.path).is_ok_and(|metadata| metadata.permissions().readonly()) {
            return Err("Selected configuration is read-only; no file was changed".into());
        }
        let parent = self
            .path
            .parent()
            .ok_or("Selected configuration has no parent directory")?;
        // No fallback directory and no automatic parent creation.
        let mut staged = tempfile::Builder::new()
            .prefix(".harbor-save-")
            .tempfile_in(parent)
            .map_err(|_| "Could not stage selected configuration")?;
        preserve_access(&self.path, staged.path())?;
        staged
            .write_all(text.as_bytes())
            .and_then(|_| staged.as_file().sync_all())
            .map_err(|_| "Could not write/sync staged configuration; original is unchanged")?;
        before_replace(&self.path)?;
        replace_selected(&self.path, self.original.as_deref(), staged)?;
        self.committed = Some((profile.clone(), text.into_bytes()));
        Ok(loaded)
    }
}

fn reject_link(path: &Path) -> Result<(), String> {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        #[cfg(windows)]
        let linked = {
            use std::os::windows::fs::MetadataExt;
            use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        };
        #[cfg(not(windows))]
        let linked = metadata.file_type().is_symlink();
        if linked {
            return Err("Linked configuration files cannot be replaced by quick save".into());
        }
    }
    Ok(())
}

#[cfg(windows)]
fn preserve_access(source: &Path, destination: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::Security::{
            DACL_SECURITY_INFORMATION, GetFileSecurityW, PROTECTED_DACL_SECURITY_INFORMATION,
            PSECURITY_DESCRIPTOR, SetFileSecurityW,
        },
        core::PCWSTR,
    };
    if !source.exists() {
        return Ok(());
    }
    let source = source
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let destination = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let mut length = 0;
    unsafe {
        let _ = GetFileSecurityW(
            PCWSTR(source.as_ptr()),
            DACL_SECURITY_INFORMATION.0,
            None,
            0,
            &mut length,
        );
    }
    if length == 0 {
        return Err("Could not inspect configuration access permissions".into());
    }
    let mut storage = vec![0_u64; (length as usize).div_ceil(8)];
    let descriptor = PSECURITY_DESCRIPTOR(storage.as_mut_ptr().cast());
    unsafe {
        GetFileSecurityW(
            PCWSTR(source.as_ptr()),
            DACL_SECURITY_INFORMATION.0,
            Some(descriptor),
            length,
            &mut length,
        )
        .ok()
        .map_err(|_| "Could not read configuration access permissions")?;
        SetFileSecurityW(
            PCWSTR(destination.as_ptr()),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            descriptor,
        )
        .ok()
        .map_err(|_| "Could not preserve configuration access permissions")?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn preserve_access(source: &Path, destination: &Path) -> Result<(), String> {
    if let Ok(metadata) = fs::metadata(source) {
        fs::set_permissions(destination, metadata.permissions())
            .map_err(|_| "Could not preserve configuration access permissions")?;
    }
    Ok(())
}

#[cfg(windows)]
fn replace_selected(
    path: &Path,
    original: Option<&[u8]>,
    staged: tempfile::NamedTempFile,
) -> Result<(), String> {
    replace_selected_with(path, original, staged, |staged, path| {
        staged.persist_noclobber(path).map_err(|_| ())
    })
}

#[cfg(windows)]
fn replace_selected_with(
    path: &Path,
    original: Option<&[u8]>,
    staged: tempfile::NamedTempFile,
    install: impl FnOnce(tempfile::NamedTempFile, &Path) -> Result<fs::File, ()>,
) -> Result<(), String> {
    use std::io::Read;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
        FILE_SHARE_READ,
    };
    const DELETE_ACCESS: u32 = 0x0001_0000;
    let Some(original) = original else {
        staged.persist_noclobber(path).map_err(
            |_| "Configuration appeared or installation failed; existing file was not overwritten",
        )?;
        return Ok(());
    };
    reject_link(path)?;
    let mut guard = fs::OpenOptions::new()
        .access_mode(FILE_GENERIC_READ.0 | DELETE_ACCESS)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .share_mode(FILE_SHARE_READ.0)
        .open(path)
        .map_err(|_| "Configuration is busy or unavailable; nothing saved")?;
    if guard
        .metadata()
        .map_err(|_| "Could not inspect configuration")?
        .file_attributes()
        & FILE_ATTRIBUTE_REPARSE_POINT.0
        != 0
    {
        return Err("Linked configuration files cannot be replaced by quick save".into());
    }
    let mut bytes = Vec::new();
    guard
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not recheck selected configuration")?;
    if bytes != original {
        return Err(
            "Configuration changed at commit; nothing saved. Return to edit and retry".into(),
        );
    }
    let backup = tempfile::Builder::new()
        .prefix(".harbor-save-recovery-")
        .tempfile_in(path.parent().unwrap())
        .map_err(|_| "Could not reserve recovery file")?;
    let backup_path = backup.path().to_owned();
    backup
        .close()
        .map_err(|_| "Could not prepare recovery path")?;
    rename_guarded(&guard, &backup_path)
        .map_err(|_| "Could not replace selected configuration; original is unchanged")?;
    match install(staged, path) {
        Ok(file) => {
            if file.sync_all().is_err() {
                return Err(format!(
                    "New configuration installed but sync failed; original retained at {}. Inspect/reload before retrying",
                    backup_path.display()
                ));
            }
            drop(guard);
            let _ = fs::remove_file(&backup_path);
            Ok(())
        }
        Err(_) => {
            if rename_guarded(&guard, path).is_ok() {
                Err("Could not install configuration; original restored. Retry after correcting file access".into())
            } else {
                Err(format!(
                    "Configuration path changed during installation; it was not overwritten. Original retained at {}",
                    backup_path.display()
                ))
            }
        }
    }
}

#[cfg(windows)]
fn rename_guarded(file: &fs::File, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
    use windows::{
        Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{FILE_RENAME_INFO, FileRenameInfo, SetFileInformationByHandle},
        },
        core::PCWSTR,
    };
    let destination = destination.as_os_str().encode_wide().collect::<Vec<_>>();
    let bytes = std::mem::offset_of!(FILE_RENAME_INFO, FileName) + destination.len() * 2;
    // Aligned, owned flexible-array storage; no replacement flag is set.
    let mut storage = vec![0_u64; bytes.div_ceil(8)];
    let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        (*info).FileNameLength = (destination.len() * 2) as u32;
        std::ptr::copy_nonoverlapping(
            PCWSTR(destination.as_ptr()).0,
            (*info).FileName.as_mut_ptr(),
            destination.len(),
        );
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileRenameInfo,
            info.cast(),
            bytes as u32,
        )
        .map_err(|_| std::io::Error::last_os_error())
    }
}

#[cfg(not(windows))]
fn replace_selected(_: &Path, _: Option<&[u8]>, _: tempfile::NamedTempFile) -> Result<(), String> {
    Err("Conflict-safe quick save is currently supported only on Windows".into())
}

#[cfg(test)]
mod resume_prefill_tests {
    use super::*;
    use crate::resume_state::{PersistedResumeRecord, ResumeRecordStatus};

    #[test]
    fn quick_save_prefills_supported_agent_from_verified_osc7577_record() {
        let dir = tempfile::tempdir().expect("tempdir");
        let provenance = harbor_pty::LaunchProvenance {
            program: "pwsh.exe".into(),
            args: vec![],
            initial_directory: dir.path().to_path_buf(),
            configured_environment: Default::default(),
        };
        let record = PersistedResumeRecord {
            id: 1,
            session_id: 7,
            pid: 123,
            parent_pid: None,
            process_start_time_100ns: 1,
            report_time: 100,
            argv: vec![r"C:\tools\pi.exe".into(), "--session".into(), "abc".into()],
            report_cwd: Some(dir.path().to_string_lossy().into_owned()),
            os_cwd: None,
            exited_at_unix_ms: None,
            status: ResumeRecordStatus::Active,
        };
        let draft = capture_recipe_with_resume(SessionIdDto(7), &provenance, None, Some(&record))
            .expect("capture draft");
        let project = draft.project.expect("prefilled project");
        assert_eq!(project.environment, ProjectEnvironment::LocalPwsh);
        let agent = project.agent.expect("prefilled agent");
        assert_eq!(agent.program, "pi");
        assert_eq!(agent.args, vec!["--session", "abc"]);

        // Unsupported program (e.g. nvim) leaves project empty.
        let nvim = PersistedResumeRecord {
            argv: vec!["nvim".into()],
            ..record
        };
        let draft_nvim =
            capture_recipe_with_resume(SessionIdDto(7), &provenance, None, Some(&nvim))
                .expect("capture nvim draft");
        assert!(draft_nvim.project.is_none());
    }
}
