//! Bounded sliding-window rate limiter for terminal notifications.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use harbor_ipc::protocol::SessionIdDto;

pub const DEFAULT_PER_SESSION_LIMIT: usize = 3;
pub const DEFAULT_GLOBAL_LIMIT: usize = 10;
pub const DEFAULT_WINDOW: Duration = Duration::from_secs(5);

/// Enforces both per-session and global notification caps within a sliding window.
#[derive(Debug)]
pub struct NotificationRateLimiter {
    per_session_limit: usize,
    global_limit: usize,
    window: Duration,
    per_session: HashMap<SessionIdDto, VecDeque<Instant>>,
    global: VecDeque<Instant>,
}

impl Default for NotificationRateLimiter {
    fn default() -> Self {
        Self::new(
            DEFAULT_PER_SESSION_LIMIT,
            DEFAULT_GLOBAL_LIMIT,
            DEFAULT_WINDOW,
        )
    }
}

impl NotificationRateLimiter {
    pub fn new(per_session_limit: usize, global_limit: usize, window: Duration) -> Self {
        Self {
            per_session_limit,
            global_limit,
            window,
            per_session: HashMap::new(),
            global: VecDeque::new(),
        }
    }

    fn prune(queue: &mut VecDeque<Instant>, now: Instant, window: Duration) {
        while let Some(&front) = queue.front() {
            if now.saturating_duration_since(front) >= window {
                queue.pop_front();
            } else {
                break;
            }
        }
    }

    /// Returns `true` and records the event if both per-session and global quotas allow it.
    pub fn allow(&mut self, session_id: SessionIdDto, now: Instant) -> bool {
        Self::prune(&mut self.global, now, self.window);
        if self.global.len() >= self.global_limit {
            return false;
        }

        let session_queue = self.per_session.entry(session_id).or_default();
        Self::prune(session_queue, now, self.window);
        if session_queue.len() >= self.per_session_limit {
            return false;
        }

        session_queue.push_back(now);
        self.global.push_back(now);
        true
    }

    pub fn remove_session(&mut self, session_id: SessionIdDto) {
        self.per_session.remove(&session_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppresses_per_session_burst_and_recovers_after_window() {
        let start = Instant::now();
        let window = Duration::from_secs(5);
        let mut limiter = NotificationRateLimiter::new(2, 10, window);
        let s1 = SessionIdDto(1);
        let s2 = SessionIdDto(2);

        assert!(limiter.allow(s1, start));
        assert!(limiter.allow(s1, start + Duration::from_millis(100)));
        assert!(!limiter.allow(s1, start + Duration::from_millis(200)));
        // Another session still has its own quota.
        assert!(limiter.allow(s2, start + Duration::from_millis(250)));

        // Recovers once the oldest event expires from the window.
        assert!(limiter.allow(s1, start + window));
        assert!(limiter.allow(s1, start + window + Duration::from_millis(100)));
        assert!(!limiter.allow(s1, start + window + Duration::from_millis(150)));
    }

    #[test]
    fn enforces_global_cap_across_sessions_and_recovers() {
        let start = Instant::now();
        let window = Duration::from_secs(5);
        let mut limiter = NotificationRateLimiter::new(5, 3, window);

        assert!(limiter.allow(SessionIdDto(1), start));
        assert!(limiter.allow(SessionIdDto(2), start + Duration::from_millis(10)));
        assert!(limiter.allow(SessionIdDto(3), start + Duration::from_millis(20)));
        assert!(!limiter.allow(SessionIdDto(4), start + Duration::from_millis(30)));

        assert!(limiter.allow(SessionIdDto(4), start + window));
    }

    #[test]
    fn remove_session_clears_per_session_history() {
        let start = Instant::now();
        let mut limiter = NotificationRateLimiter::new(1, 10, Duration::from_secs(5));
        let s1 = SessionIdDto(1);

        assert!(limiter.allow(s1, start));
        assert!(!limiter.allow(s1, start));
        limiter.remove_session(s1);
        assert!(limiter.allow(s1, start));
    }
}
