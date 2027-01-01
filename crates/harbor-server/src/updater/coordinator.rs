//! Server-side background/manual update check, confirmation, and verified staging coordinator.

use std::fs;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use harbor_config::{UpdateSettings, default_updates_dir};
use harbor_ipc::endpoint::PipeEndpoint;
use harbor_ipc::protocol::{
    UpdateChannelDto, UpdateConfirmationDto, UpdatePackageKindDto, UpdateSummaryDto,
};

use crate::runtime::ServerControl;
use crate::updater::applier::{ApplyTarget, ApplyUpdatePlan, spawn_detached_applier};
use crate::updater::core::{
    BuildIdentity, DEFAULT_RELEASE_REPO_BASE, InstallKind, MAX_MANIFEST_BYTES, MAX_PACKAGE_BYTES,
    MsiScope, ReleaseChannel, ReleaseManifest, UpdateComparison, compare_update,
    parse_manifest_json, resolve_channel_plan, verify_file_sha256_and_size,
};
use crate::updater::http::{download_to_file, fetch_text};
use crate::updater::install::detect_install_kind;

const STARTUP_CHECK_DELAY: Duration = Duration::from_secs(30);

pub fn to_channel_dto(channel: ReleaseChannel) -> UpdateChannelDto {
    match channel {
        ReleaseChannel::Stable => UpdateChannelDto::Stable,
        ReleaseChannel::Nightly => UpdateChannelDto::Nightly,
    }
}

pub fn from_channel_dto(channel: UpdateChannelDto) -> ReleaseChannel {
    match channel {
        UpdateChannelDto::Stable => ReleaseChannel::Stable,
        UpdateChannelDto::Nightly => ReleaseChannel::Nightly,
    }
}

fn to_package_kind_dto(install: &InstallKind) -> UpdatePackageKindDto {
    match install {
        InstallKind::Msi {
            scope: MsiScope::PerUser,
            ..
        } => UpdatePackageKindDto::MsiPerUser,
        InstallKind::Msi {
            scope: MsiScope::PerMachine,
            ..
        } => UpdatePackageKindDto::MsiPerMachine,
        InstallKind::Portable { .. } | InstallKind::UnpackagedDev { .. } => {
            UpdatePackageKindDto::PortableZip
        }
    }
}

/// Completed background worker event sent back to the authoritative server event loop.
pub enum UpdateWorkerEvent {
    CheckCompleted {
        interactive: bool,
        open_confirm: bool,
        requested_channel: ReleaseChannel,
        config_pinned_channel: Option<ReleaseChannel>,
        result: Result<ReleaseManifest, String>,
    },
    DownloadFinished {
        result: Result<(ApplyUpdatePlan, PathBuf), String>,
    },
}

/// Candidate release metadata shared between `UpdateCoordinator::available` and `PendingUpdate`.
#[derive(Clone)]
struct UpdateCandidate {
    manifest: ReleaseManifest,
    is_channel_switch: bool,
    is_msi_downgrade: bool,
    config_pinned_channel: Option<ReleaseChannel>,
}

/// Pending user-confirmed update candidate held until the client responds or replaces it.
struct PendingUpdate {
    generation: u64,
    candidate: UpdateCandidate,
    dto: UpdateConfirmationDto,
}

/// Server-owned coordinator for channel-aware update checks and explicit-confirmation staging.
pub struct UpdateCoordinator {
    local: BuildIdentity,
    install_kind: InstallKind,
    releases_base_url: String,
    allow_loopback_http: bool,
    staging_root: PathBuf,
    session_override: Option<ReleaseChannel>,
    next_check_at: Option<Instant>,
    busy: bool,
    next_generation: u64,
    available: Option<UpdateCandidate>,
    pending_confirm: Option<PendingUpdate>,
}

impl UpdateCoordinator {
    pub fn new(settings: UpdateSettings, instance_key: Option<&str>) -> Self {
        let local = BuildIdentity::current();
        let exe_path = std::env::current_exe().ok();
        let install_kind = exe_path
            .as_deref()
            .map(detect_install_kind)
            .unwrap_or_else(|| InstallKind::UnpackagedDev {
                exe_dir: PathBuf::new(),
            });
        let staging_root = default_updates_dir(instance_key);
        let mut coord = Self {
            local,
            install_kind,
            releases_base_url: DEFAULT_RELEASE_REPO_BASE.to_owned(),
            allow_loopback_http: false,
            staging_root,
            session_override: None,
            next_check_at: None,
            busy: false,
            next_generation: 1,
            available: None,
            pending_confirm: None,
        };
        coord.schedule_next_check(settings, Instant::now(), true);
        coord
    }

    #[cfg(test)]
    pub fn new_for_test(
        local: BuildIdentity,
        install_kind: InstallKind,
        releases_base_url: String,
        staging_root: PathBuf,
        settings: UpdateSettings,
    ) -> Self {
        let mut coord = Self {
            local,
            install_kind,
            releases_base_url,
            allow_loopback_http: true,
            staging_root,
            session_override: None,
            next_check_at: None,
            busy: false,
            next_generation: 1,
            available: None,
            pending_confirm: None,
        };
        coord.schedule_next_check(settings, Instant::now(), true);
        coord
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn local_build(&self) -> &BuildIdentity {
        &self.local
    }

    pub fn effective_channel(&self, settings: UpdateSettings) -> UpdateChannelDto {
        let plan = resolve_channel_plan(&self.local, settings, self.session_override, None);
        to_channel_dto(plan.target_channel)
    }

    /// Updates the session-scoped target channel without spawning a network check or opening UI.
    pub fn select_channel(&mut self, channel: ReleaseChannel) -> Result<(), String> {
        if self.busy {
            return Err("An update operation is already in progress.".to_owned());
        }
        self.session_override = Some(channel);
        if self
            .available
            .as_ref()
            .is_some_and(|candidate| candidate.manifest.channel != channel)
        {
            self.available = None;
        }
        if self
            .pending_confirm
            .as_ref()
            .is_some_and(|pending| pending.candidate.manifest.channel != channel)
        {
            self.pending_confirm = None;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn session_override(&self) -> Option<ReleaseChannel> {
        self.session_override
    }

    #[cfg(test)]
    pub fn next_check_at(&self) -> Option<Instant> {
        self.next_check_at
    }

    pub fn available_summary(&self) -> Option<UpdateSummaryDto> {
        let candidate = self.available.as_ref()?;
        Some(self.build_summary(candidate))
    }

    pub fn pending_confirmation_dto(&self) -> Option<UpdateConfirmationDto> {
        self.pending_confirm.as_ref().map(|p| p.dto.clone())
    }

    pub fn on_config_reloaded(&mut self, settings: UpdateSettings, now: Instant) {
        self.schedule_next_check(settings, now, false);
    }

    fn schedule_next_check(&mut self, settings: UpdateSettings, now: Instant, initial: bool) {
        let plan = resolve_channel_plan(&self.local, settings, self.session_override, None);
        if !plan.auto_background_enabled {
            self.next_check_at = None;
            return;
        }
        let delay = if initial {
            STARTUP_CHECK_DELAY
        } else {
            Duration::from_secs(u64::from(settings.check_interval_hours) * 3600)
        };
        self.next_check_at = Some(now + delay);
    }

    pub fn poll_background_check(
        &mut self,
        settings: UpdateSettings,
        now: Instant,
        control_tx: &mpsc::Sender<ServerControl>,
    ) {
        let Some(due) = self.next_check_at else {
            return;
        };
        if now < due || self.busy {
            return;
        }
        self.schedule_next_check(settings, now, false);
        let plan = resolve_channel_plan(&self.local, settings, self.session_override, None);
        if !plan.auto_background_enabled {
            return;
        }
        self.spawn_check(
            plan.target_channel,
            plan.config_pinned_channel,
            false,
            false,
            control_tx,
        );
    }

    pub fn start_manual_check(
        &mut self,
        settings: UpdateSettings,
        open_confirm: bool,
        control_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(), String> {
        if self.busy {
            return Err("An update operation is already in progress.".to_owned());
        }
        let plan = resolve_channel_plan(&self.local, settings, self.session_override, None);
        self.spawn_check(
            plan.target_channel,
            plan.config_pinned_channel,
            true,
            open_confirm,
            control_tx,
        );
        Ok(())
    }

    pub fn start_channel_switch(
        &mut self,
        settings: UpdateSettings,
        channel: ReleaseChannel,
        control_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(), String> {
        if self.busy {
            return Err("An update operation is already in progress.".to_owned());
        }
        // Session-scoped runtime override only — never mutates config.toml.
        self.session_override = Some(channel);
        let plan =
            resolve_channel_plan(&self.local, settings, self.session_override, Some(channel));
        self.spawn_check(
            plan.target_channel,
            plan.config_pinned_channel,
            true,
            true,
            control_tx,
        );
        Ok(())
    }

    fn spawn_check(
        &mut self,
        target_channel: ReleaseChannel,
        config_pinned_channel: Option<ReleaseChannel>,
        interactive: bool,
        open_confirm: bool,
        control_tx: &mpsc::Sender<ServerControl>,
    ) {
        self.busy = true;
        let url = target_channel.manifest_url(&self.releases_base_url);
        let allow_loopback = self.allow_loopback_http;
        let tx = control_tx.clone();
        let _ = thread::Builder::new()
            .name("harbor-server-updater".into())
            .spawn(move || {
                let result = fetch_text(&url, MAX_MANIFEST_BYTES, allow_loopback)
                    .and_then(|body| parse_manifest_json(&body, target_channel, allow_loopback));
                let _ = tx.send(ServerControl::UpdateEvent(Box::new(
                    UpdateWorkerEvent::CheckCompleted {
                        interactive,
                        open_confirm,
                        requested_channel: target_channel,
                        config_pinned_channel,
                        result,
                    },
                )));
            });
    }

    pub fn request_install_available(
        &mut self,
        active_session_count: usize,
        restore_session_enabled: bool,
    ) -> Result<UpdateConfirmationDto, String> {
        if self.busy {
            return Err("An update operation is already in progress.".to_owned());
        }
        let Some(candidate) = self.available.clone() else {
            return Err("No update is currently available. Check for updates first.".to_owned());
        };
        Ok(self.create_pending_confirmation(
            candidate,
            active_session_count,
            restore_session_enabled,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn handle_check_completed(
        &mut self,
        interactive: bool,
        open_confirm: bool,
        requested_channel: ReleaseChannel,
        config_pinned_channel: Option<ReleaseChannel>,
        result: Result<ReleaseManifest, String>,
        active_session_count: usize,
        restore_session_enabled: bool,
    ) -> CheckOutcome {
        self.busy = false;
        let manifest = match result {
            Ok(m) => m,
            Err(err) => {
                return CheckOutcome {
                    notice: interactive.then(|| (true, format!("Update check failed: {err}"))),
                    confirmation: None,
                    spawn_frontend: false,
                };
            }
        };

        match compare_update(&self.local, &manifest, &self.install_kind) {
            UpdateComparison::UpToDate => {
                self.available = None;
                self.pending_confirm = None;
                CheckOutcome {
                    notice: interactive.then(|| {
                        (
                            false,
                            format!(
                                "Harbor is up to date on {} ({}).",
                                requested_channel.as_str(),
                                self.local.display_version()
                            ),
                        )
                    }),
                    confirmation: None,
                    spawn_frontend: false,
                }
            }
            UpdateComparison::Available {
                is_channel_switch,
                is_msi_downgrade,
            } => {
                let candidate = UpdateCandidate {
                    manifest,
                    is_channel_switch,
                    is_msi_downgrade,
                    config_pinned_channel,
                };
                self.available = Some(candidate.clone());
                if open_confirm {
                    let dto = self.create_pending_confirmation(
                        candidate,
                        active_session_count,
                        restore_session_enabled,
                    );
                    CheckOutcome {
                        notice: None,
                        confirmation: Some(dto),
                        spawn_frontend: true,
                    }
                } else {
                    let label = if candidate.is_channel_switch {
                        format!(
                            "Channel switch ready: {} -> {} ({}). Run 'Update: Install available update' to confirm.",
                            self.local.display_version(),
                            candidate.manifest.display_version,
                            candidate.manifest.channel.as_str()
                        )
                    } else {
                        format!(
                            "Update available: {} -> {} ({}). Run 'Update: Install available update' to confirm.",
                            self.local.display_version(),
                            candidate.manifest.display_version,
                            candidate.manifest.channel.as_str()
                        )
                    };
                    CheckOutcome {
                        notice: Some((false, label)),
                        confirmation: None,
                        spawn_frontend: false,
                    }
                }
            }
        }
    }

    fn create_pending_confirmation(
        &mut self,
        candidate: UpdateCandidate,
        active_session_count: usize,
        restore_session_enabled: bool,
    ) -> UpdateConfirmationDto {
        let generation = self.next_generation;
        self.next_generation += 1;
        let asset = candidate.manifest.asset_for(&self.install_kind);
        let summary = self.build_summary(&candidate);
        let dto = UpdateConfirmationDto {
            generation,
            summary,
            package_kind: to_package_kind_dto(&self.install_kind),
            package_name: asset.name.clone(),
            package_size: asset.size,
            expected_sha256: asset.sha256.clone(),
            active_session_count,
            restore_session_enabled,
            config_pinned_channel: candidate.config_pinned_channel.map(to_channel_dto),
        };
        self.pending_confirm = Some(PendingUpdate {
            generation,
            candidate,
            dto: dto.clone(),
        });
        dto
    }

    fn build_summary(&self, candidate: &UpdateCandidate) -> UpdateSummaryDto {
        UpdateSummaryDto {
            current_display_version: self.local.display_version(),
            current_channel: self.local.channel.map(to_channel_dto),
            target_display_version: candidate.manifest.display_version.clone(),
            target_version: candidate.manifest.version.clone(),
            target_channel: to_channel_dto(candidate.manifest.channel),
            is_channel_switch: candidate.is_channel_switch,
            is_msi_downgrade: candidate.is_msi_downgrade,
        }
    }

    pub fn respond_confirmation(
        &mut self,
        generation: u64,
        confirmed: bool,
        client_pid: Option<u32>,
        endpoint: &PipeEndpoint,
        control_tx: &mpsc::Sender<ServerControl>,
    ) -> Option<(bool, String)> {
        let pending = self.pending_confirm.take()?;
        if pending.generation != generation {
            // Stale generation: restore current pending confirmation unchanged.
            self.pending_confirm = Some(pending);
            return None;
        }
        if !confirmed {
            return Some((false, "Update cancelled.".to_owned()));
        }
        if self.busy {
            return Some((
                true,
                "An update operation is already in progress.".to_owned(),
            ));
        }
        if let InstallKind::UnpackagedDev { .. } = self.install_kind {
            return Some((
                true,
                "In-place auto-update is disabled for unpackaged development builds. Use a packaged MSI or Portable ZIP."
                    .to_owned(),
            ));
        }

        let target = match &self.install_kind {
            InstallKind::Portable { root_dir } => ApplyTarget::Portable {
                root_dir: root_dir.clone(),
            },
            InstallKind::Msi {
                scope,
                install_dir,
                product_code,
            } => {
                if pending.candidate.is_msi_downgrade && product_code.is_none() {
                    return Some((
                        true,
                        "Guided MSI downgrade could not find the installed product code. Uninstall the newer nightly MSI manually before installing stable."
                            .to_owned(),
                    ));
                }
                ApplyTarget::Msi {
                    scope: *scope,
                    install_dir: install_dir.clone(),
                    product_code: product_code.clone(),
                    is_downgrade: pending.candidate.is_msi_downgrade,
                }
            }
            InstallKind::UnpackagedDev { .. } => unreachable!(),
        };

        let asset = pending
            .candidate
            .manifest
            .asset_for(&self.install_kind)
            .clone();
        let stage_dir = self.staging_root.clone();
        let pkg_path = stage_dir.join(&asset.name);
        let allow_loopback = self.allow_loopback_http;
        let mut wait_pids = vec![std::process::id()];
        if let Some(pid) = client_pid {
            wait_pids.push(pid);
        }
        let relaunch_args = endpoint.cli_args();

        self.busy = true;
        // Keep metadata available so user can retry if download fails.
        self.available = Some(pending.candidate);
        let tx = control_tx.clone();
        let _ = thread::Builder::new()
            .name("harbor-server-updater-dl".into())
            .spawn(move || {
                let res = (|| {
                    download_to_file(
                        &asset.download_url,
                        &pkg_path,
                        MAX_PACKAGE_BYTES,
                        allow_loopback,
                    )?;
                    if let Err(err) =
                        verify_file_sha256_and_size(&pkg_path, &asset.sha256, asset.size)
                    {
                        let _ = fs::remove_file(&pkg_path);
                        return Err(err);
                    }
                    let plan = ApplyUpdatePlan {
                        package_path: pkg_path,
                        expected_sha256: asset.sha256,
                        expected_size: asset.size,
                        wait_pids,
                        relaunch_args,
                        target,
                    };
                    Ok((plan, stage_dir))
                })();
                let _ = tx.send(ServerControl::UpdateEvent(Box::new(
                    UpdateWorkerEvent::DownloadFinished { result: res },
                )));
            });

        Some((
            false,
            "Downloading and verifying update package...".to_owned(),
        ))
    }

    pub fn handle_download_finished(
        &mut self,
        result: Result<(ApplyUpdatePlan, PathBuf), String>,
    ) -> Result<(), String> {
        self.busy = false;
        let (plan, stage_dir) = result?;
        spawn_detached_applier(&plan, &stage_dir)
    }
}

pub struct CheckOutcome {
    pub notice: Option<(bool, String)>,
    pub confirmation: Option<UpdateConfirmationDto>,
    pub spawn_frontend: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater::core::Sha256;
    use crate::updater::core::hex_lower;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    #[test]
    fn coordinator_checks_mock_server_tracks_override_and_verifies_download() {
        let dir = tempfile::tempdir().unwrap();
        let payload = b"fake-portable-zip-bytes";
        let mut h = Sha256::new();
        h.update(payload);
        let sha = hex_lower(&h.finalize());

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}/releases");
        let sha_clone = sha.clone();
        let payload_len = payload.len();
        let server_thread = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req_buf = [0u8; 1024];
                let n = stream.read(&mut req_buf).unwrap();
                let req = String::from_utf8_lossy(&req_buf[..n]);
                if req.contains("manifest.json") {
                    let body = format!(
                        r#"{{
                            "schema_version": 1,
                            "channel": "nightly",
                            "tag": "nightly",
                            "version": "0.2.2",
                            "display_version": "0.2.2-nightly.5+1111111",
                            "build_number": 5,
                            "commit": "1111111111111111111111111111111111111111",
                            "published_at": "2026-12-29T00:00:00Z",
                            "run_url": "http://{addr}/runs/1",
                            "assets": {{
                                "msi": {{
                                    "name": "harbor-nightly.msi",
                                    "sha256": "{sha_clone}",
                                    "size": {payload_len},
                                    "download_url": "http://{addr}/harbor-nightly.msi"
                                }},
                                "portable_zip": {{
                                    "name": "harbor-nightly.zip",
                                    "sha256": "{sha_clone}",
                                    "size": {payload_len},
                                    "download_url": "http://{addr}/harbor-nightly.zip"
                                }}
                            }}
                        }}"#
                    );
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                } else {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {payload_len}\r\nConnection: close\r\n\r\n"
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                    stream.write_all(payload).unwrap();
                }
            }
        });

        let local = BuildIdentity {
            version: "0.2.2".into(),
            channel: Some(ReleaseChannel::Stable),
            commit: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
            build_number: None,
        };
        let install = InstallKind::Portable {
            root_dir: dir.path().join("portable"),
        };
        let settings = UpdateSettings {
            channel: harbor_config::UpdateChannel::Stable,
            check: true,
            check_interval_hours: 24,
        };
        let mut coord = UpdateCoordinator::new_for_test(
            local,
            install,
            base_url,
            dir.path().join("stage"),
            settings,
        );
        let (tx, rx) = mpsc::channel();
        coord
            .start_channel_switch(settings, ReleaseChannel::Nightly, &tx)
            .unwrap();
        assert_eq!(coord.session_override(), Some(ReleaseChannel::Nightly));

        let ev = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let ServerControl::UpdateEvent(ev) = ev else {
            panic!("expected CheckCompleted");
        };
        let UpdateWorkerEvent::CheckCompleted {
            interactive,
            open_confirm,
            requested_channel,
            config_pinned_channel,
            result,
        } = *ev
        else {
            panic!("expected CheckCompleted");
        };
        let outcome = coord.handle_check_completed(
            interactive,
            open_confirm,
            requested_channel,
            config_pinned_channel,
            result,
            2,
            false,
        );
        let dto = outcome.confirmation.expect("expected confirmation DTO");
        assert_eq!(dto.config_pinned_channel, Some(UpdateChannelDto::Stable));
        assert!(dto.summary.is_channel_switch);
        assert_eq!(dto.active_session_count, 2);

        let ep = harbor_ipc::endpoint::resolve_pipe_name_with_overrides(Some("t"), None);
        coord.respond_confirmation(dto.generation, true, Some(999), &ep, &tx);
        let dl = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let ServerControl::UpdateEvent(dl) = dl else {
            panic!("expected DownloadFinished");
        };
        let UpdateWorkerEvent::DownloadFinished { result, .. } = *dl else {
            panic!("expected DownloadFinished");
        };
        let (plan, _) = result.expect("download & SHA-256 verification should succeed");
        assert_eq!(plan.expected_sha256, sha);
        assert!(plan.package_path.is_file());
        server_thread.join().unwrap();
    }

    #[test]
    fn unbranded_dev_build_skips_automatic_background_checks() {
        let dir = tempfile::tempdir().unwrap();
        let local = BuildIdentity {
            version: "0.2.2".into(),
            channel: None,
            commit: None,
            build_number: None,
        };
        let coord = UpdateCoordinator::new_for_test(
            local,
            InstallKind::UnpackagedDev {
                exe_dir: dir.path().to_path_buf(),
            },
            "http://127.0.0.1:1/releases".into(),
            dir.path().join("stage"),
            UpdateSettings::default(),
        );
        assert!(coord.next_check_at().is_none());
    }

    #[test]
    fn effective_channel_defaults_and_select_channel_does_not_start_check() {
        use crate::updater::core::{ManifestAsset, SemVer};

        let dir = tempfile::tempdir().unwrap();
        let unbranded = BuildIdentity {
            version: "0.2.6".into(),
            channel: None,
            commit: None,
            build_number: None,
        };
        let mut coord = UpdateCoordinator::new_for_test(
            unbranded,
            InstallKind::UnpackagedDev {
                exe_dir: dir.path().to_path_buf(),
            },
            "http://127.0.0.1:1/releases".into(),
            dir.path().join("stage"),
            UpdateSettings::default(),
        );
        assert_eq!(
            coord.effective_channel(UpdateSettings::default()),
            UpdateChannelDto::Stable
        );

        let nightly_local = BuildIdentity {
            version: "0.2.6".into(),
            channel: Some(ReleaseChannel::Nightly),
            commit: Some("abcdef1".into()),
            build_number: Some(1),
        };
        let nightly_coord = UpdateCoordinator::new_for_test(
            nightly_local,
            InstallKind::UnpackagedDev {
                exe_dir: dir.path().to_path_buf(),
            },
            "http://127.0.0.1:1/releases".into(),
            dir.path().join("stage-n"),
            UpdateSettings::default(),
        );
        assert_eq!(
            nightly_coord.effective_channel(UpdateSettings::default()),
            UpdateChannelDto::Nightly
        );

        let dummy_asset = ManifestAsset {
            name: "harbor.msi".into(),
            sha256: "0".repeat(64),
            size: 1,
            download_url: "https://example.invalid/harbor.msi".into(),
        };
        coord.available = Some(UpdateCandidate {
            manifest: ReleaseManifest {
                schema_version: 1,
                channel: ReleaseChannel::Stable,
                tag: "v0.2.7".into(),
                version: "0.2.7".into(),
                semver: SemVer {
                    major: 0,
                    minor: 2,
                    patch: 7,
                },
                display_version: "0.2.7".into(),
                build_number: None,
                commit: "abcdef1".into(),
                published_at: "2027-01-01T00:00:00Z".into(),
                run_url: "https://example.invalid/run".into(),
                msi: dummy_asset.clone(),
                portable_zip: dummy_asset,
            },
            is_channel_switch: false,
            is_msi_downgrade: false,
            config_pinned_channel: None,
        });
        coord.select_channel(ReleaseChannel::Nightly).unwrap();
        assert!(!coord.is_busy());
        assert_eq!(coord.session_override(), Some(ReleaseChannel::Nightly));
        assert_eq!(
            coord.effective_channel(UpdateSettings::default()),
            UpdateChannelDto::Nightly
        );
        assert!(coord.available_summary().is_none());
    }
}
