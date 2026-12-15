//! Explicit Host policy. Terminal OSC parsing never inspects the filesystem.
pub(crate) mod project;
use std::{collections::BTreeMap, path::PathBuf};

use harbor_app::profiles::ProfileLaunchIntent;
use harbor_config::{ProfileId, SessionProfile};
use harbor_pty::{ExecutablePolicy, LocalDirectory, ShellCommand};
use harbor_terminal::WorkingDirectoryMetadata;

/// Shared Host transaction: validate source/current identity before reserving a tab,
/// then let TabManager publish only successfully created resources.
pub(crate) fn create_tab(
    tabs: &mut harbor_app::tab_manager::TabManager,
    profiles: &BTreeMap<ProfileId, SessionProfile>,
    intent: &ProfileLaunchIntent,
    factory: impl FnOnce(
        harbor_app::tab_manager::SessionId,
        harbor_widget::scene::primitive::ExternalDrawId,
        &ShellCommand,
    ) -> anyhow::Result<harbor_app::tab_manager::TerminalTabResources>,
) -> anyhow::Result<harbor_app::tab_manager::TabActionOutcome> {
    let metadata = if let Some(source) = intent.source {
        anyhow::ensure!(
            tabs.active_live(source),
            "profile source is no longer active and live"
        );
        tabs.session_working_directory(source)
    } else {
        None
    };
    let command = resolve(profiles, intent, metadata)?;
    tabs.create_tab(|id, draw| factory(id, draw, &command))
}
pub(crate) struct ResolvedLaunch {
    command: ShellCommand,
    // Keep local directory identities pinned until process creation completes.
    _local_directory: Option<LocalDirectory>,
}

impl std::ops::Deref for ResolvedLaunch {
    type Target = ShellCommand;
    fn deref(&self) -> &Self::Target {
        &self.command
    }
}

pub(crate) fn resolve(
    profiles: &BTreeMap<ProfileId, SessionProfile>,
    intent: &ProfileLaunchIntent,
    metadata: Option<&WorkingDirectoryMetadata>,
) -> anyhow::Result<ResolvedLaunch> {
    // Project directories belong to their saved environment, never local OSC 7 policy.
    let profile = profiles
        .get(&intent.profile)
        .ok_or_else(|| anyhow::anyhow!("selected profile is no longer available"))?;
    if let Some(recipe) = &profile.project {
        anyhow::ensure!(
            intent.directory.is_none(),
            "project presets use their reviewed project directory"
        );
        return Ok(ResolvedLaunch {
            command: project::resolve(profile, recipe)?,
            _local_directory: None,
        });
    }
    let mut command = crate::tab_coordinator::configured_shell(&profile.launch);
    command.executable_policy = ExecutablePolicy::Strict;
    let mut local = None;
    command.directory = Some(
        if let Some(directory) = intent.directory.as_ref().or(command.directory.as_ref()) {
            // Explicit/configured failures are not bypassed by metadata or process cwd.
            anyhow::ensure!(directory.is_absolute(), "launch directory must be absolute");
            anyhow::ensure!(
                !directory.as_os_str().to_string_lossy().contains('\0'),
                "launch directory contains NUL"
            );
            anyhow::ensure!(
                directory.is_dir(),
                "selected launch directory is unavailable or not a directory"
            );
            directory.clone()
        } else if let Some(directory) = metadata.and_then(local_directory) {
            let path = directory.path().to_path_buf();
            local = Some(directory);
            path
        } else {
            std::env::current_dir()?
        },
    );
    Ok(ResolvedLaunch {
        command,
        _local_directory: local,
    })
}

#[cfg(test)]
fn native_local_path(metadata: &WorkingDirectoryMetadata) -> Option<PathBuf> {
    harbor_pty::native_local_path(metadata.host(), metadata.path())
}

pub(crate) fn local_directory(metadata: &WorkingDirectoryMetadata) -> Option<LocalDirectory> {
    harbor_pty::local_directory(metadata.host(), metadata.path())
}

pub(crate) fn inspect_local_directory(path: PathBuf) -> Option<LocalDirectory> {
    harbor_pty::inspect_local_directory(path)
}

#[cfg(test)]
mod tests;
