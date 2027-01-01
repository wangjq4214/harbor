//! Launch command, shell inheritance, and directory resolution for server sessions.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, ensure};
use harbor_config::{ProfileId, SessionProfile};
use harbor_ipc::protocol::{GroupIdDto, SessionIdDto};
use harbor_pty::{ExecutablePolicy, LocalDirectory, ShellCommand};

use super::{ServerWorkspace, project_launch, shell_inherit};

pub(super) fn validate_explicit_directory(raw: &str) -> Result<PathBuf> {
    ensure!(!raw.is_empty(), "launch directory must not be empty");
    ensure!(!raw.contains('\0'), "launch directory contains NUL");
    validate_explicit_directory_path(Path::new(raw))
}

fn validate_explicit_directory_path(dir: &Path) -> Result<PathBuf> {
    ensure!(dir.is_absolute(), "launch directory must be absolute");
    ensure!(
        !dir.as_os_str().to_string_lossy().contains('\0'),
        "launch directory contains NUL"
    );
    ensure!(
        dir.is_dir(),
        "selected launch directory is unavailable or not a directory: {}",
        dir.display()
    );
    Ok(dir.to_path_buf())
}

pub(super) fn profile_shell_command(
    profile: &SessionProfile,
    directory: Option<PathBuf>,
    inject_osc7577_token: bool,
) -> ShellCommand {
    ShellCommand {
        executable_policy: ExecutablePolicy::Strict,
        program: profile.launch.program.clone(),
        args: profile.launch.args.clone(),
        environment: profile.launch.environment.clone(),
        directory,
        inject_osc7577_token,
        pane_id: None,
        shell_integration_dir: None,
    }
}

fn resolve_group_directory_with(
    raw: &str,
    expand: impl FnOnce(&str) -> std::result::Result<PathBuf, &'static str>,
) -> Result<PathBuf> {
    harbor_config::validate_directory_string(raw, expand)
        .map_err(|msg| anyhow!("group default directory invalid: {msg}"))
}

#[cfg(test)]
pub(super) fn resolve_group_directory_with_home(raw: &str, home: Option<&Path>) -> Result<PathBuf> {
    resolve_group_directory_with(raw, |path| {
        harbor_config::expand_tilde_path_with(path, home)
    })
}

impl ServerWorkspace {
    pub(super) fn resolve_group_directory(&self, raw: &str) -> Result<PathBuf> {
        resolve_group_directory_with(raw, harbor_config::expand_tilde_path)
    }

    pub(super) fn resolve_shell_integration_dir(&mut self, enabled: bool) -> Option<PathBuf> {
        if !enabled {
            return None;
        }
        if let Some(cached) = &self.shell_integration_materialized {
            return Some(cached.clone());
        }
        let target = self.shell_integration_dir.clone()?;
        match crate::shell_integration::materialize_scripts(&target) {
            Ok(dir) => {
                self.shell_integration_materialized = Some(dir.clone());
                Some(dir)
            }
            Err(err) => {
                tracing::warn!(
                    path = %target.display(),
                    %err,
                    "failed to materialize shell integration scripts; launching without injection"
                );
                None
            }
        }
    }

    pub(super) fn default_shell_in_dir(&self, directory: Option<PathBuf>) -> ShellCommand {
        let program = self.settings.shell.program.clone();
        let inject_osc7577_token = self.should_inject_osc7577_token(program.as_deref());
        ShellCommand {
            program,
            args: self.settings.shell.args.clone(),
            environment: self.settings.shell.environment.clone(),
            directory,
            inject_osc7577_token,
            ..ShellCommand::default()
        }
    }

    pub(super) fn default_shell_command(&self) -> ShellCommand {
        let directory = self
            .settings
            .shell
            .directory
            .clone()
            .or_else(|| harbor_config::default_launch_directory().ok());
        self.default_shell_in_dir(directory)
    }

    pub(super) fn session_program_hint(&self, session_id: SessionIdDto) -> Option<String> {
        let session = self.sessions.get(&session_id)?;
        session
            .terminal
            .launch_provenance()
            .map(|p| p.program.to_string_lossy().into_owned())
            .or_else(|| {
                session
                    .profile_id
                    .as_ref()
                    .and_then(|id| self.settings.profiles.get(id.as_str()))
                    .and_then(|p| p.launch.program.clone())
            })
            .or_else(|| self.settings.shell.program.clone())
    }

    pub(super) fn validated_session_local_directory(
        &self,
        session_id: SessionIdDto,
    ) -> Option<LocalDirectory> {
        let meta = self.sessions.get(&session_id)?.working_directory.as_ref()?;
        harbor_pty::local_directory(meta.host(), meta.path())
    }

    pub(super) fn validated_session_local_directory_for_program(
        &self,
        session_id: SessionIdDto,
        program_override: Option<&str>,
    ) -> Option<LocalDirectory> {
        if let Some(local) = self.validated_session_local_directory(session_id) {
            return Some(local);
        }
        let program = program_override
            .map(str::to_owned)
            .or_else(|| self.session_program_hint(session_id));
        if !shell_inherit::is_posix_windows_shell(program.as_deref()) {
            return None;
        }
        let meta = self.sessions.get(&session_id)?.working_directory.as_ref()?;
        let win_path = shell_inherit::translate_msys_drive_path(meta.path())?;
        harbor_pty::local_directory(meta.host(), &win_path)
    }

    pub(super) fn session_group_id(&self, session_id: SessionIdDto) -> Option<GroupIdDto> {
        self.topology.session_group_id(session_id)
    }

    pub(super) fn active_session_in_group(&self, group_id: GroupIdDto) -> Option<SessionIdDto> {
        self.topology.active_session_in_group(group_id)
    }

    pub(super) fn shell_command_for_group_fallback(
        &self,
        group_id: Option<GroupIdDto>,
    ) -> Result<ShellCommand> {
        if let Some(gid) = group_id {
            let group = self.topology.require_group(gid)?;
            if let Some(raw) = group.default_directory.as_deref() {
                let directory = self.resolve_group_directory(raw)?;
                return Ok(self.default_shell_in_dir(Some(directory)));
            }
        }
        Ok(self.default_shell_command())
    }

    pub(super) fn shell_command_for_group(
        &self,
        group_id: Option<GroupIdDto>,
    ) -> Result<(ShellCommand, Option<LocalDirectory>)> {
        if let Some(gid) = group_id {
            let _ = self.topology.require_group(gid)?;
            if let Some(active_sid) = self.active_session_in_group(gid)
                && let Some(local) =
                    self.validated_session_local_directory_for_program(active_sid, None)
            {
                let mut cmd = self.default_shell_command();
                cmd.directory = Some(local.path().to_path_buf());
                return Ok((cmd, Some(local)));
            }
            return Ok((self.shell_command_for_group_fallback(Some(gid))?, None));
        }
        Ok((self.default_shell_command(), None))
    }

    pub(super) fn resolve_target_group(
        &self,
        source_session: Option<SessionIdDto>,
        target_group: Option<GroupIdDto>,
    ) -> Option<GroupIdDto> {
        target_group
            .or_else(|| source_session.and_then(|sid| self.session_group_id(sid)))
            .or_else(|| self.topology.active_tab_group())
    }

    #[cfg(test)]
    pub(super) fn resolve_profile_launch(
        &self,
        profile_id: &str,
        source_session: Option<SessionIdDto>,
        target_group: Option<GroupIdDto>,
        explicit_directory: Option<&Path>,
    ) -> Result<(ShellCommand, Option<LocalDirectory>)> {
        let effective_group = self.resolve_target_group(source_session, target_group);
        self.resolve_profile_launch_in_group(
            profile_id,
            source_session,
            effective_group,
            explicit_directory,
        )
    }

    pub(super) fn resolve_profile_launch_in_group(
        &self,
        profile_id: &str,
        source_session: Option<SessionIdDto>,
        effective_group: Option<GroupIdDto>,
        explicit_directory: Option<&Path>,
    ) -> Result<(ShellCommand, Option<LocalDirectory>)> {
        let profile = self
            .settings
            .profiles
            .get(profile_id)
            .ok_or_else(|| anyhow!("unknown profile '{profile_id}'"))?;
        let group = effective_group
            .map(|gid| self.topology.require_group(gid))
            .transpose()?;
        if let Some(recipe) = &profile.project {
            ensure!(
                explicit_directory.is_none(),
                "project presets use their reviewed project directory"
            );
            return Ok((project_launch::resolve(profile, recipe)?, None));
        }
        let mut pinned = None;
        let directory =
            if let Some(dir) = explicit_directory.or(profile.launch.directory.as_deref()) {
                validate_explicit_directory_path(dir)?
            } else if let Some(raw_group_dir) = group.and_then(|g| g.default_directory.as_deref()) {
                self.resolve_group_directory(raw_group_dir)?
            } else if let Some(sid) = source_session.or_else(|| self.topology.active_session_id())
                && let Some(local) = self.validated_session_local_directory_for_program(
                    sid,
                    profile.launch.program.as_deref(),
                )
            {
                let path = local.path().to_path_buf();
                pinned = Some(local);
                path
            } else {
                harbor_config::default_launch_directory()?
            };
        let command = profile_shell_command(profile, Some(directory), false);
        Ok((command, pinned))
    }

    pub(super) fn resolve_split_command(
        &self,
        source_session_id: SessionIdDto,
    ) -> Result<(ShellCommand, Option<LocalDirectory>, Option<ProfileId>)> {
        let session = self.sessions.get(&source_session_id);
        let source_profile_id = session.and_then(|s| s.profile_id.as_ref());
        let source_profile =
            source_profile_id.and_then(|id| self.settings.profiles.get(id.as_str()));
        let is_resumed = session.is_some_and(|s| s.is_resumed_session);
        let provenance = session.and_then(|s| s.terminal.launch_provenance());
        let meta = session.and_then(|s| s.working_directory.as_ref());
        let (mut cmd, split_profile_id) = shell_inherit::base_split_command(
            source_profile_id,
            source_profile,
            is_resumed,
            self.default_shell_command(),
        );
        cmd.inject_osc7577_token = self.should_inject_osc7577_token(cmd.program.as_deref());

        if shell_inherit::is_wsl_program(cmd.program.as_deref()) {
            if let Some(meta) = meta
                && shell_inherit::apply_wsl_working_directory(&mut cmd.args, meta)
            {
                return Ok((cmd, None, split_profile_id));
            }
            if let Some(local) = self.validated_session_local_directory(source_session_id) {
                shell_inherit::strip_wsl_cd_args(&mut cmd.args);
                cmd.directory = Some(local.path().to_path_buf());
                return Ok((cmd, Some(local), split_profile_id));
            }
        } else if let Some(local) = self.validated_session_local_directory_for_program(
            source_session_id,
            cmd.program.as_deref(),
        ) {
            cmd.directory = Some(local.path().to_path_buf());
            return Ok((cmd, Some(local), split_profile_id));
        }

        // Owning group.default_directory takes precedence over source initial_directory
        // (and fails visibly when explicitly configured but invalid per ADR 0123 / 0128).
        if let Some(gid) = self.session_group_id(source_session_id) {
            let group = self.topology.require_group(gid)?;
            if let Some(raw) = group.default_directory.as_deref() {
                let directory = self.resolve_group_directory(raw)?;
                cmd.directory = Some(directory);
                return Ok((cmd, None, split_profile_id));
            }
        }

        if let Some(prov) = provenance
            && let Some(local) = harbor_pty::inspect_local_directory(prov.initial_directory.clone())
        {
            cmd.directory = Some(local.path().to_path_buf());
            return Ok((cmd, Some(local), split_profile_id));
        }

        let fallback = self.default_shell_command();
        cmd.directory = fallback.directory;
        Ok((cmd, None, split_profile_id))
    }

    pub(super) fn resolve_scratchpad_command(&self) -> (ShellCommand, Option<LocalDirectory>) {
        let mut cmd = self.default_shell_command();
        let pinned = self.topology.active_session_id().and_then(|active_sid| {
            let local = self.validated_session_local_directory_for_program(
                active_sid,
                cmd.program.as_deref(),
            )?;
            cmd.directory = Some(local.path().to_path_buf());
            Some(local)
        });
        (cmd, pinned)
    }

    pub(super) fn resolve_fallback_directory(
        &self,
        group_default_dir: Option<&str>,
    ) -> Option<PathBuf> {
        group_default_dir
            .and_then(|raw| self.resolve_group_directory(raw).ok())
            .or_else(|| {
                self.settings
                    .shell
                    .directory
                    .as_deref()
                    .filter(|p| p.is_absolute() && p.is_dir())
                    .map(Path::to_path_buf)
            })
            .or_else(|| harbor_config::default_launch_directory().ok())
    }
}
