//! Application configuration-notice state and expiry/deduplication policy.

use std::time::{Duration, Instant};

const NOTIFICATION_DURATION: Duration = Duration::from_secs(3);

/// Independent feedback sources: recovery of reload must not hide observation
/// or operation failures. This is presentation state, not configuration state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfigurationNoticeSource {
    Startup,
    Reload,
    Observation,
    Resource,
    Operation,
    Command,
    QuickSave,
    Terminal,
    Update,
}

#[derive(Clone, Default)]
pub struct ConfigurationNotices {
    entries: Vec<(ConfigurationNoticeSource, Option<String>, String, bool)>,
    deadline: Option<Instant>,
    pub revision: u64,
}

impl ConfigurationNotices {
    /// Returns whether content, dismissal history or the expiry deadline changed.
    pub fn publish(&mut self, source: ConfigurationNoticeSource, message: Option<String>) -> bool {
        self.publish_titled_at(source, None, message, Instant::now())
    }

    /// Publishes a terminal notification with an optional custom title.
    pub fn publish_terminal(&mut self, title: Option<String>, message: String) -> bool {
        self.publish_titled_at(
            ConfigurationNoticeSource::Terminal,
            title,
            Some(message),
            Instant::now(),
        )
    }

    #[cfg(test)]
    fn publish_at(
        &mut self,
        source: ConfigurationNoticeSource,
        message: Option<String>,
        now: Instant,
    ) -> bool {
        self.publish_titled_at(source, None, message, now)
    }

    fn publish_titled_at(
        &mut self,
        source: ConfigurationNoticeSource,
        title: Option<String>,
        message: Option<String>,
        now: Instant,
    ) -> bool {
        // Expiry is a real update even when this publication itself is a duplicate.
        let expired = self.expire(now);
        let existing = self.entries.iter().position(|entry| entry.0 == source);
        if let Some(index) = existing {
            if message.as_ref() == Some(&self.entries[index].2)
                && (source != ConfigurationNoticeSource::Terminal || self.entries[index].1 == title)
            {
                return expired;
            }
            self.entries.remove(index);
        } else if message.is_none() {
            return expired;
        }
        if let Some(message) = message {
            self.entries.push((source, title, message, false));
            self.deadline = Some(now + NOTIFICATION_DURATION);
        }
        self.revision += 1;
        if !self.entries.iter().any(|entry| !entry.3) {
            self.deadline = None;
        }
        true
    }

    pub fn title(&self) -> &str {
        let mut visible = self.entries.iter().filter(|entry| !entry.3);
        let Some((source, custom_title, _, _)) = visible.next() else {
            return "Notification";
        };
        if visible.next().is_some() {
            return "Notifications";
        }
        if let Some(title) = custom_title.as_deref() {
            return title;
        }
        match source {
            ConfigurationNoticeSource::Startup => "Startup configuration",
            ConfigurationNoticeSource::Reload => "Configuration reload",
            ConfigurationNoticeSource::Observation => "Configuration watching",
            ConfigurationNoticeSource::Resource => "Resource operation",
            ConfigurationNoticeSource::Operation => "Operation",
            ConfigurationNoticeSource::Command => "Command",
            ConfigurationNoticeSource::QuickSave => "Save preset",
            ConfigurationNoticeSource::Terminal => "Terminal",
            ConfigurationNoticeSource::Update => "Update",
        }
    }

    pub fn message(&self) -> Option<String> {
        let messages = self
            .entries
            .iter()
            .filter(|entry| !entry.3)
            .map(|entry| entry.2.as_str())
            .collect::<Vec<_>>();
        (!messages.is_empty()).then(|| messages.join("\n\n"))
    }

    pub fn dismiss(&mut self, revision: u64) -> bool {
        if revision != self.revision
            || (self.deadline.is_none() && self.entries.iter().all(|entry| entry.3))
        {
            return false;
        }
        self.deadline = None;
        for entry in &mut self.entries {
            entry.3 = true;
        }
        true
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub(crate) fn expire(&mut self, now: Instant) -> bool {
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            self.dismiss(self.revision);
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ConfigurationNoticeSource as Source;

    #[test]
    fn change_results_include_expiry_and_dismissal_history_but_exclude_no_ops() {
        let start = Instant::now();
        let mut notices = ConfigurationNotices::default();
        assert!(!notices.publish_at(Source::Reload, None, start));
        assert!(!notices.dismiss(0));
        assert!(notices.publish_at(Source::Reload, Some("Invalid settings".into()), start));
        let revision = notices.revision;
        let deadline = notices.deadline().unwrap();
        assert!(!notices.publish_at(
            Source::Reload,
            Some("Invalid settings".into()),
            start + std::time::Duration::from_secs(1),
        ));
        assert_eq!(notices.deadline(), Some(deadline));
        assert!(!notices.dismiss(revision + 1));
        assert!(
            notices.publish_at(Source::Reload, Some("Invalid settings".into()), deadline,),
            "an identical publication still commits overdue expiry"
        );
        assert!(notices.message().is_none());
        assert_eq!(notices.deadline(), None);
        assert!(!notices.dismiss(revision));
        assert!(!notices.publish_at(Source::Reload, Some("Invalid settings".into()), deadline,));
        assert!(
            notices.publish_at(Source::Reload, None, deadline),
            "recovery retires history"
        );
        assert!(notices.publish_at(Source::Reload, Some("Invalid settings".into()), deadline));
        assert!(notices.dismiss(notices.revision));
        assert!(!notices.dismiss(notices.revision));

        assert!(notices.publish_at(Source::Command, Some("Failed".into()), deadline));
        let next_deadline = notices.deadline().unwrap();
        assert!(
            notices.publish_at(Source::Observation, None, next_deadline),
            "even an absent-source clear must publish an overdue expiry"
        );
        assert!(notices.message().is_none());
    }

    #[test]
    fn headings_describe_only_visible_notice_sources() {
        let mut notices = ConfigurationNotices::default();
        notices.publish(Source::Reload, Some("Invalid settings".into()));
        assert_eq!(notices.title(), "Configuration reload");
        notices.publish(Source::Resource, Some("Resource failed".into()));
        assert_eq!(notices.title(), "Notifications");
        notices.publish(Source::Reload, None);
        assert_eq!(notices.title(), "Resource operation");
        notices.dismiss(notices.revision);
        notices.publish(Source::Command, Some("Command failed".into()));
        assert_eq!(
            notices.title(),
            "Command",
            "dismissed sources must not contaminate heading"
        );
    }

    #[test]
    fn every_notice_including_errors_expires_at_three_seconds_without_resurrection() {
        let start = Instant::now();
        for source in [
            Source::Startup,
            Source::Reload,
            Source::Observation,
            Source::Resource,
            Source::Operation,
            Source::Command,
            Source::QuickSave,
            Source::Update,
        ] {
            let mut notices = ConfigurationNotices::default();
            notices.publish_at(source, Some("Unrecovered error".into()), start);
            assert_eq!(notices.deadline(), Some(start + Duration::from_secs(3)));
            notices.publish_at(
                source,
                Some("Unrecovered error".into()),
                start + Duration::from_secs(2),
            );
            assert!(!notices.expire(start + Duration::from_millis(2999)));
            assert!(notices.message().is_some());
            assert!(notices.expire(start + Duration::from_secs(3)));
            assert_eq!(notices.message(), None);
            assert_eq!(notices.deadline(), None);
            assert!(!notices.expire(start + Duration::from_secs(4)));
            notices.publish_at(
                source,
                Some("Unrecovered error".into()),
                start + Duration::from_secs(5),
            );
            assert_eq!(
                notices.message(),
                None,
                "expiry preserves duplicate suppression"
            );
            assert_eq!(notices.deadline(), None);
            notices.publish_at(source, None, start + Duration::from_secs(6));
            notices.publish_at(
                source,
                Some("Unrecovered error".into()),
                start + Duration::from_secs(7),
            );
            assert!(
                notices.message().is_some(),
                "a new episode after recovery remains reportable"
            );
        }
    }

    #[test]
    fn changed_notice_gets_its_own_deadline_and_stale_dismissal_cannot_hide_it() {
        let start = Instant::now();
        let mut notices = ConfigurationNotices::default();
        notices.publish_at(Source::Reload, Some("First failure".into()), start);
        let stale = notices.revision;
        notices.publish_at(
            Source::Reload,
            Some("Different failure".into()),
            start + Duration::from_secs(2),
        );
        notices.dismiss(stale);
        assert_eq!(notices.deadline(), Some(start + Duration::from_secs(5)));
        assert!(!notices.expire(start + Duration::from_secs(3)));
        assert_eq!(notices.message().as_deref(), Some("Different failure"));
        assert!(notices.expire(start + Duration::from_secs(5)));
    }

    #[test]
    fn manual_dismissal_and_recovery_cancel_deadlines_without_extending_other_errors() {
        let start = Instant::now();
        let mut notices = ConfigurationNotices::default();
        notices.publish_at(Source::Reload, Some("Invalid settings".into()), start);
        notices.publish_at(
            Source::Resource,
            Some("Resource failed".into()),
            start + Duration::from_secs(1),
        );
        notices.publish_at(Source::Reload, None, start + Duration::from_secs(2));
        assert_eq!(notices.deadline(), Some(start + Duration::from_secs(4)));
        notices.dismiss(notices.revision);
        assert_eq!(notices.deadline(), None);
        assert!(!notices.expire(start + Duration::from_secs(4)));
        notices.publish_at(
            Source::Resource,
            Some("Different resource failed".into()),
            start + Duration::from_secs(5),
        );
        notices.publish_at(Source::Resource, None, start + Duration::from_secs(6));
        assert_eq!(notices.deadline(), None);
        assert_eq!(notices.message(), None);
    }

    #[test]
    fn publishing_after_a_missed_deadline_does_not_revive_old_errors() {
        let start = Instant::now();
        let mut notices = ConfigurationNotices::default();
        notices.publish_at(Source::Resource, Some("Old failure".into()), start);
        notices.publish_at(
            Source::Command,
            Some("New failure".into()),
            start + Duration::from_secs(4),
        );
        assert_eq!(notices.message().as_deref(), Some("New failure"));
        assert_eq!(notices.deadline(), Some(start + Duration::from_secs(7)));
    }

    #[test]
    fn terminal_notification_supports_custom_title_default_and_expiry() {
        let start = Instant::now();
        let mut notices = ConfigurationNotices::default();
        assert!(notices.publish_titled_at(
            Source::Terminal,
            Some("Claude Code".into()),
            Some("Needs approval".into()),
            start,
        ));
        assert_eq!(notices.title(), "Claude Code");
        assert_eq!(notices.message().as_deref(), Some("Needs approval"));

        assert!(notices.publish_titled_at(
            Source::Terminal,
            None,
            Some("Build complete".into()),
            start + Duration::from_secs(1),
        ));
        assert_eq!(notices.title(), "Terminal");
        assert_eq!(notices.message().as_deref(), Some("Build complete"));

        assert!(notices.expire(start + Duration::from_secs(4)));
        assert_eq!(notices.message(), None);
    }
}
