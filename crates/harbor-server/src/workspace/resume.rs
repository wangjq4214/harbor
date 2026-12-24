//! OSC 7577 resume record store, trust evaluation, DTO conversion, and launch prep.

use std::path::Path;

use anyhow::{Result, bail};
use harbor_config::{ResumePolicy, ResumeSettings, ResumeTrustDecision};
use harbor_ipc::protocol::{PendingResumeRecordDto, SessionIdDto};
use harbor_pty::ShellCommand;

use crate::resume_state::{PersistedResumeRecord, ResumeRecordStore};

/// Cohesive owner of OSC 7577 resume state and elevation-aware trust policy.
pub(super) struct ResumeCoordinator {
    store: ResumeRecordStore,
    is_elevated: bool,
}

impl ResumeCoordinator {
    pub(super) fn load(config_path: Option<&Path>, instance_key: Option<&str>) -> Self {
        let resume_records_path = config_path
            .and_then(Path::parent)
            .map(|dir| harbor_config::resume_records_path_in_dir(dir, instance_key));
        let owner_sid =
            harbor_pty::current_user_sid_string().unwrap_or_else(|_| "unknown".to_owned());
        let is_elevated = harbor_pty::is_current_process_elevated();
        let store = ResumeRecordStore::load(resume_records_path, owner_sid);
        Self { store, is_elevated }
    }

    pub(super) fn is_elevated(&self) -> bool {
        self.is_elevated
    }

    pub(super) fn store(&self) -> &ResumeRecordStore {
        &self.store
    }

    pub(super) fn store_mut(&mut self) -> &mut ResumeRecordStore {
        &mut self.store
    }

    pub(super) fn should_inject_token(
        &self,
        settings: &ResumeSettings,
        program: Option<&str>,
    ) -> bool {
        settings.policy != ResumePolicy::Deny
            && (!self.is_elevated || settings.allow_elevated)
            && !crate::resume_executor::is_non_local_launcher(program)
    }

    pub(super) fn record_for_session(
        &self,
        session_id: SessionIdDto,
    ) -> Option<&PersistedResumeRecord> {
        self.store.record_for_session(session_id.0)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_report(
        &mut self,
        session_id: SessionIdDto,
        pid: u32,
        parent_pid: Option<u32>,
        start_time_100ns: u64,
        time: u64,
        argv: Vec<String>,
        report_cwd: Option<String>,
        os_cwd: Option<String>,
    ) {
        self.store.record_report(
            session_id.0,
            pid,
            parent_pid,
            start_time_100ns,
            time,
            argv,
            report_cwd,
            os_cwd,
        );
    }

    pub(super) fn remove_pid(&mut self, session_id: SessionIdDto, pid: u32) {
        self.store.remove_pid(session_id.0, pid);
    }

    pub(super) fn discard_session(&mut self, session_id: SessionIdDto) {
        self.store.discard_session(session_id.0);
    }

    pub(super) fn reap_exited(&mut self, now_unix_ms: u64) {
        self.store
            .reap_exited_processes(now_unix_ms, harbor_pty::is_process_alive_with_start_time);
    }

    pub(super) fn persist_for_shutdown(&self) {
        self.store
            .persist_for_shutdown(crate::resume_state::current_unix_ms());
    }

    pub(super) fn discard_record(&mut self, record_id: u64) -> bool {
        self.store.take_pending_by_id(record_id).is_some()
    }

    pub(super) fn discard_all(&mut self) -> usize {
        self.store.take_all_pending().len()
    }

    /// Returns token-free, display-escaped DTOs for all pending OSC 7577 resume records.
    pub(super) fn pending_dtos(&self, settings: &ResumeSettings) -> Vec<PendingResumeRecordDto> {
        self.store
            .pending_records()
            .iter()
            .map(|record| {
                let decision =
                    harbor_config::evaluate_resume_trust(settings, &record.argv, self.is_elevated);
                let (suspected_credentials, warning) = match decision {
                    ResumeTrustDecision::Confirm {
                        suspected_credentials: true,
                    } => (
                        true,
                        Some(
                            "Suspected credential arguments detected; review carefully before resuming."
                                .to_owned(),
                        ),
                    ),
                    ResumeTrustDecision::Denied { reason } => (
                        harbor_config::project::suspected_credentials(&record.argv),
                        Some(reason.to_owned()),
                    ),
                    _ => (false, None),
                };
                let program = record
                    .argv
                    .first()
                    .map(|p| harbor_config::escape_resume_display(p))
                    .unwrap_or_default();
                let cwd = record
                    .report_cwd
                    .as_deref()
                    .or(record.os_cwd.as_deref())
                    .map(harbor_config::escape_resume_display);
                PendingResumeRecordDto {
                    id: record.id,
                    escaped_command: harbor_config::format_escaped_command(&record.argv),
                    program,
                    arg_count: record.argv.len(),
                    cwd,
                    report_time: record.report_time,
                    suspected_credentials,
                    warning,
                }
            })
            .collect()
    }

    pub(super) fn eligible_auto_resume_ids(&self, settings: &ResumeSettings) -> Vec<u64> {
        self.store
            .pending_records()
            .iter()
            .filter(|record| {
                matches!(
                    harbor_config::evaluate_resume_trust(settings, &record.argv, self.is_elevated),
                    ResumeTrustDecision::AutoResume
                )
            })
            .map(|r| r.id)
            .collect()
    }

    /// Validates trust policy and builds the launch `ShellCommand` for `record_id`.
    /// Removes the record on denial or build failure so failed launches are never retried.
    pub(super) fn prepare_launch(
        &mut self,
        record_id: u64,
        settings: &ResumeSettings,
        fallback_dir: &Path,
    ) -> Result<Option<ShellCommand>> {
        let Some(record) = self
            .store
            .pending_records()
            .iter()
            .find(|r| r.id == record_id)
            .cloned()
        else {
            return Ok(None);
        };
        let decision =
            harbor_config::evaluate_resume_trust(settings, &record.argv, self.is_elevated);
        if let ResumeTrustDecision::Denied { reason } = decision {
            self.store.mark_failed_and_remove(record_id);
            bail!("{reason}");
        }
        match crate::resume_executor::build_resume_shell_command(&record, fallback_dir) {
            Ok(cmd) => Ok(Some(cmd)),
            Err(err) => {
                self.store.mark_failed_and_remove(record_id);
                Err(err)
            }
        }
    }

    pub(super) fn complete_launch(&mut self, record_id: u64, succeeded: bool) {
        if succeeded {
            self.store.take_pending_by_id(record_id);
        } else {
            self.store.mark_failed_and_remove(record_id);
        }
    }
}
