use crate::{AudioSettings, Error, Invite, LocalRoom, MemberState, Shared, Snapshot};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};
use tokio::sync::watch;

const PROFILE_FILE: &str = "preference.yml";

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Language {
    #[default]
    #[serde(rename = "auto")]
    System,
    #[serde(rename = "zh-CN")]
    Chinese,
    #[serde(rename = "en")]
    English,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Locale {
    Chinese,
    #[default]
    English,
}

pub fn system_language() -> String {
    sys_locale::get_locale().unwrap_or_default()
}

impl Language {
    pub fn resolve(self, system: &str) -> Locale {
        let zh = system
            .split(['-', '_'])
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("zh"));
        match self {
            Self::Chinese => Locale::Chinese,
            Self::System if zh => Locale::Chinese,
            _ => Locale::English,
        }
    }

    pub fn current(self) -> Locale {
        self.resolve(&system_language())
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub language: Language,
    pub theme: Theme,
    pub ptt: bool,
    pub ptt_key: String, // 保留原界面的单键代码，如 Backquote、KeyV。
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            language: Language::System,
            theme: Theme::System,
            ptt: false,
            ptt_key: "Backquote".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecentRoom {
    pub id: u64,
    pub name: String,
}

fn room_id(link: &str) -> u64 {
    // 快照只传本地记录的标识。重入时再从引擎取回完整邀请。
    u64::from_be_bytes(Sha256::digest(link.as_bytes())[..8].try_into().unwrap())
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Profile {
    history: Vec<String>,
    nickname: String,
    preferences: Preferences,
    audio: AudioSettings,
}

impl Profile {
    fn read(dir: &Path) -> io::Result<Self> {
        let bytes = match std::fs::read(dir.join(PROFILE_FILE)) {
            Ok(data) => data,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => return Err(err),
        };
        let mut profile: Self = yaml_serde::from_slice(&bytes).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("无法解析 {PROFILE_FILE}"),
            )
        })?;
        profile.normalize_history();
        Ok(profile)
    }

    fn normalize_history(&mut self) {
        let mut history = vec![];
        for link in self.history.iter().filter_map(|s| s.parse::<Invite>().ok()) {
            let link = link.to_link();
            if !history.contains(&link) {
                history.push(link);
            }
            if history.len() == 6 {
                break;
            }
        }
        self.history = history;
    }

    fn save(&self, dir: &Path) -> io::Result<()> {
        crate::config::ensure_dir(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        let data = yaml_serde::to_string(self).map_err(io::Error::other)?;
        temp.write_all(data.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist(dir.join(PROFILE_FILE)).map_err(|e| e.error)?;
        Ok(())
    }

    fn recent_rooms(&self) -> Vec<RecentRoom> {
        self.history
            .iter()
            .filter_map(|link| {
                let room = link.parse::<Invite>().ok()?;
                Some(RecentRoom {
                    id: room_id(link),
                    name: room.name().to_owned(),
                })
            })
            .collect()
    }

    pub fn initial(&self) -> Snapshot {
        Snapshot {
            local: MemberState::new(&self.nickname, self.preferences.ptt, false)
                .unwrap_or_default(),
            locale: self.preferences.language.current(),
            preferences: self.preferences.clone(),
            settings: self.audio.clone(),
            recent: self.recent_rooms(),
            ..Default::default()
        }
    }
}

pub(crate) struct Store {
    pub profile: Profile,
    pub dir: Option<PathBuf>,
}

impl Store {
    pub fn memory() -> Self {
        Self {
            profile: Profile::default(),
            dir: None,
        }
    }

    pub fn open(dir: &Path) -> io::Result<Self> {
        Ok(Self {
            profile: Profile::read(dir)?,
            dir: Some(dir.to_owned()),
        })
    }

    pub fn writer(self, shared: Shared) -> Writer {
        let target = self.dir.map(|dir| {
            let (tx, mut rx) = watch::channel(self.profile.clone());
            // 合并连续的设置变更。最后一个值写完后才能关闭引擎。
            let task = tokio::spawn(async move {
                while rx.changed().await.is_ok() {
                    let latest = rx.borrow_and_update().clone();
                    let path = dir.clone();
                    let result = tokio::task::spawn_blocking(move || latest.save(&path)).await;
                    if !matches!(result, Ok(Ok(()))) {
                        shared.preferences_not_saved();
                        tracing::warn!("无法保存设置");
                    }
                }
            });
            (tx, task)
        });
        Writer {
            profile: self.profile,
            target,
        }
    }
}

type Target = (watch::Sender<Profile>, tokio::task::JoinHandle<()>);

pub(crate) struct Writer {
    profile: Profile,
    target: Option<Target>,
}

impl Writer {
    pub fn remember(&mut self, room: &LocalRoom, snapshot: &mut Snapshot) {
        let invite = room.share_invite();
        self.profile.history.retain(|s| *s != invite);
        self.profile.history.insert(0, invite);
        self.profile.history.truncate(6);
        snapshot.recent = self.profile.recent_rooms();
        self.save(snapshot);
    }

    pub fn rejoin(&self, id: u64) -> Result<LocalRoom, Error> {
        let link = self
            .profile
            .history
            .iter()
            .find(|s| room_id(s) == id)
            .ok_or(Error::UnknownRoom)?;
        Ok(LocalRoom::from_invite(link)?)
    }

    pub fn remove(&mut self, id: u64, snapshot: &mut Snapshot) {
        self.profile.history.retain(|s| room_id(s) != id);
        snapshot.recent = self.profile.recent_rooms();
        self.save(snapshot);
    }

    pub fn save(&mut self, snapshot: &Snapshot) {
        self.profile.nickname = snapshot.local.nickname().to_owned();
        self.profile.preferences.clone_from(&snapshot.preferences);
        self.profile.audio.clone_from(&snapshot.settings);
        if let Some((tx, _)) = &self.target {
            tx.send_replace(self.profile.clone());
        }
    }

    pub async fn close(self) {
        if let Some((tx, task)) = self.target {
            drop(tx);
            let _ = task.await;
        }
    }
}
