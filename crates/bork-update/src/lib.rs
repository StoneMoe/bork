//! 正式版的发布渠道。检查和下载按需在后台执行，不持有房间、配置或设备标识。
mod manifest;
#[cfg(test)]
mod tests;
mod transport;

pub use manifest::Target;
use manifest::{Channel, Release, hex32, stable};
use serde::Serialize;
use std::fs::File;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Phase {
    Checking,
    Current,
    Available,
    Downloading,
    Ready,
    CheckFailed,
    DownloadFailed,
}

#[derive(Clone, Debug, Serialize)]
pub struct State {
    pub phase: Phase,
    pub version: String,
    pub received: u64,
    pub size: u64,
}

struct Status {
    phase: Phase,
    checked: Option<Instant>,
    release: Option<Release>,
    received: u64,
    file: Option<File>,
}

struct Shared {
    channel: Channel,
    dir: PathBuf,
    wake: Box<dyn Fn() + Send + Sync>,
    status: Mutex<Status>,
}

#[derive(Clone)]
pub struct Updater(Arc<Shared>);

impl Updater {
    pub fn new(target: Target, wake: impl Fn() + Send + Sync + 'static) -> Option<Self> {
        Self::new_in(target, wake, std::env::temp_dir())
    }

    pub fn new_in(
        target: Target,
        wake: impl Fn() + Send + Sync + 'static,
        dir: PathBuf,
    ) -> Option<Self> {
        // 本地开发、商店包和 Git 描述串不参加直接分发。
        let channel = Channel {
            current: stable(option_env!("BORK_VERSION")?)?,
            key: hex32(option_env!("BORK_UPDATE_KEY")?)?,
            target,
        };
        let updater = Self(Arc::new(Shared {
            channel,
            dir,
            wake: Box::new(wake),
            status: Mutex::new(Status {
                phase: Phase::Current,
                checked: None,
                release: None,
                file: None,
                received: 0,
            }),
        }));
        updater.check();
        Some(updater)
    }

    pub fn state(&self) -> State {
        let status = self.0.status.lock().unwrap();
        State {
            phase: status.phase,
            version: status
                .release
                .as_ref()
                .map(|r| r.version.clone())
                .unwrap_or_default(),
            size: status.release.as_ref().map_or(0, |r| r.size),
            received: status.received,
        }
    }

    pub fn check_if_due(&self) {
        let due = {
            let status = self.0.status.lock().unwrap();
            let interval = if status.phase == Phase::CheckFailed {
                1800
            } else {
                6 * 3600
            };
            status
                .checked
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(interval))
        };
        if due {
            self.check();
        }
    }

    pub fn check(&self) {
        {
            let mut status = self.0.status.lock().unwrap();
            if matches!(
                status.phase,
                Phase::Checking | Phase::Downloading | Phase::Ready
            ) {
                return;
            }
            status.phase = Phase::Checking;
            status.received = 0;
            status.checked = Some(Instant::now());
        }
        self.run(Phase::CheckFailed, |shared| {
            let release = transport::check(&shared.channel)?;
            let mut status = shared.status.lock().unwrap();
            // 已看过的新版也作为本次运行的下限，避免被旧的合法清单替换。
            if let Some(previous) = &status.release
                && release.as_ref().and_then(|r| stable(&r.version)) < stable(&previous.version)
            {
                return Err(());
            }
            status.phase = if release.is_some() {
                Phase::Available
            } else {
                Phase::Current
            };
            status.release = release;
            Ok(())
        });
    }

    pub fn download(&self) {
        // 侧载 IPA 需要用户在应用外重新签名。iOS 只检查版本。
        if matches!(self.0.channel.target, Target::Ios) {
            return;
        }
        let release = {
            let mut status = self.0.status.lock().unwrap();
            if !matches!(status.phase, Phase::Available | Phase::DownloadFailed) {
                return;
            }
            let Some(release) = status.release.clone() else {
                return;
            };
            status.phase = Phase::Downloading;
            status.received = 0;
            release
        };
        self.run(Phase::DownloadFailed, move |shared| {
            let file = transport::download(&shared.channel, &release, &shared.dir, |n| {
                shared.status.lock().unwrap().received = n;
                (shared.wake)();
            })?;
            let mut status = shared.status.lock().unwrap();
            status.received = release.size;
            status.file = Some(file);
            status.phase = Phase::Ready;
            Ok(())
        });
    }

    pub fn take_verified(&self) -> Option<File> {
        let (release, file) = {
            let mut status = self.0.status.lock().unwrap();
            let file = status.file.take()?;
            status.phase = Phase::Downloading;
            (status.release.clone()?, file)
        };
        let file = transport::verify_file(&release, file).ok();
        let mut status = self.0.status.lock().unwrap();
        status.received = 0;
        status.phase = if file.is_some() {
            Phase::Available
        } else {
            Phase::DownloadFailed
        };
        file
    }

    fn run(&self, failure: Phase, work: impl FnOnce(&Shared) -> Result<(), ()> + Send + 'static) {
        let shared = self.0.clone();
        let worker = std::thread::Builder::new()
            .name("bork-update".into())
            .spawn(move || {
                if work(&shared).is_err() {
                    shared.status.lock().unwrap().phase = failure;
                }
                (shared.wake)();
            });
        if worker.is_err() {
            self.0.status.lock().unwrap().phase = failure;
        }
    }
}
