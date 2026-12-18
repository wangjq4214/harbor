//! Server-side configuration file observation and atomic validation.

use std::{
    io,
    path::{Path, PathBuf},
    sync::mpsc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use harbor_config::{DiagnosticLevel, SettingsLoad};
use harbor_ipc::protocol::ConfigUpdateDto;

const POLL_INTERVAL: Duration = Duration::from_millis(150);
const SETTLE_INTERVAL: Duration = Duration::from_millis(150);

#[derive(PartialEq, Eq)]
enum Sample {
    Contents(Vec<u8>),
    Unavailable(io::ErrorKind),
}

impl Sample {
    fn read(path: &Path) -> Self {
        match std::fs::read(path) {
            Ok(bytes) => Self::Contents(bytes),
            Err(error) => Self::Unavailable(error.kind()),
        }
    }
}

/// Polls `config.toml` by contents so editor atomic renames never detach observation.
pub struct ServerConfigWatch {
    stop: mpsc::Sender<()>,
    worker: Option<JoinHandle<()>>,
}

impl ServerConfigWatch {
    pub fn start(
        path: Option<PathBuf>,
        notify: impl Fn() -> bool + Send + 'static,
    ) -> io::Result<Self> {
        Self::start_with_timing(path, notify, POLL_INTERVAL, SETTLE_INTERVAL)
    }

    pub fn start_with_timing(
        path: Option<PathBuf>,
        notify: impl Fn() -> bool + Send + 'static,
        poll: Duration,
        settle: Duration,
    ) -> io::Result<Self> {
        let path = path.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "could not resolve configuration path",
            )
        })?;
        let (stop, stopped) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("harbor-server-config-watch".into())
            .spawn(move || {
                let mut latest = Some(Sample::read(&path));
                let mut changed_at: Option<Instant> = None;
                loop {
                    let current = Sample::read(&path);
                    let now = Instant::now();
                    if latest.as_ref() != Some(&current) {
                        latest = Some(current);
                        changed_at = Some(now);
                    }
                    if let Some(since) = changed_at
                        && now.saturating_duration_since(since) >= settle
                    {
                        changed_at = None;
                        if !notify() {
                            break;
                        }
                    }
                    match stopped.recv_timeout(poll) {
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for ServerConfigWatch {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn config_dto_from_load(loaded: &SettingsLoad) -> ConfigUpdateDto {
    ConfigUpdateDto {
        font_family: loaded.settings.font.family.clone(),
        font_size: loaded.settings.font.size,
        palette: loaded.settings.colors,
        appearance: loaded.settings.appearance,
        osc52_write: loaded.settings.clipboard.osc52_write,
        raw_keybindings: loaded.settings.keybindings.clone(),
        profiles: loaded.settings.profiles.clone(),
        diagnostics: loaded
            .diagnostics
            .iter()
            .map(|d| (d.level == DiagnosticLevel::Error, d.message.clone()))
            .collect(),
    }
}
