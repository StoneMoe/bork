use crate::{AudioSettings, AudioStatus, audio};
use crate::{LocalRoom, Locale, Preferences, RecentRoom, profile::Store};
use crate::{Member, MemberState, NetworkConfig, PeerId, RoomError, Stage, worker};
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::thread;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Room(#[from] RoomError),
    #[error("无法启动房间或访问设备")]
    Io(#[from] io::Error),
    #[error("请先离开当前房间")]
    AlreadyJoined,
    #[error("当前不在房间内")]
    NotJoined,
    #[error("昵称最多 32 个字符，不能包含控制字符")]
    InvalidNickname,
    #[error("消息未发出 {0:?}")]
    Chat(crate::ChatError),
    #[error("这条最近房间记录已删除")]
    UnknownRoom,
    #[error("当前画面不可用")]
    ScreenUnavailable,
    #[error("正在共享屏幕")]
    Sharing,
    #[error("文件操作失败 {0:?}")]
    File(crate::FileError),
    #[error("引擎已经关闭")]
    Stopped,
}

pub enum Command {
    Create(String),
    Join(String),
    Rejoin(u64),
    ForgetRoom(u64),
    SetPreferences(Preferences),
    SystemLanguage(String),
    Leave,
    SetNickname(String),
    SetCaptureMuted(bool),
    SetPlaybackMuted(bool),
    SetAudio(AudioSettings),
    AudioSession {
        active: bool,
        capture_allowed: bool,
    },
    SendChat {
        room: PeerId,         // 选图或压缩期间可能已换房，发送前核对本次入房的身份。
        peer: Option<PeerId>, // None 表示房间聊天。
        text: String,
        image: Option<crate::ChatImage>,
    },
    OfferFile {
        id: crate::TransferId,
        room: PeerId,
        peer: Option<PeerId>,
        path: PathBuf,
    },
    AcceptFile {
        room: PeerId,
        id: crate::TransferId,
        path: PathBuf,
        mode: crate::SaveMode,
    },
    RejectFile(crate::TransferId),
    CancelFile(crate::TransferId),
    StartScreen {
        source: crate::ScreenSource,
        system_audio: bool,
    },
    StopScreen,
}

#[derive(Clone, Debug)]
pub struct RoomSnapshot {
    pub name: String,
    pub id: PeerId,
    pub listen: SocketAddr,
    pub stage: Stage,
    pub via_tunnel: bool, // 入房时的系统公网出口。
    pub members: Vec<Member>,
    pub transfers: Vec<crate::Transfer>,
    pub chat: Arc<Vec<crate::ChatMessage>>,
    pub share: crate::ShareStatus,
    pub watching: Option<(PeerId, [u8; 16])>, // 引擎仍在向播放器交付的共享。
}

#[derive(Default, Clone, Debug)]
pub struct Snapshot {
    pub room: Option<RoomSnapshot>,
    pub recent: Vec<RecentRoom>,
    pub preferences: Preferences,
    pub locale: Locale,
    pub settings: AudioSettings,
    pub audio: AudioStatus,
    pub local: MemberState,
    pub ptt_error: Option<crate::PttError>,
    pub network_error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Event {
    StateChanged,
    PreferencesNotSaved,
}

struct Observer {
    send: mpsc::SyncSender<Event>,
    wake: Box<dyn Fn() + Send + Sync>,
}

pub struct Subscription {
    _observer: Arc<Observer>,
    events: mpsc::Receiver<Event>,
    shared: Shared,
}

impl Subscription {
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.shared.snapshot()
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    pub fn wait(&self, timeout: Duration) -> Option<Event> {
        self.events.recv_timeout(timeout).ok()
    }
}

#[derive(Default)]
struct State {
    snapshot: Arc<Snapshot>,
    room: Weak<LocalRoom>, // 仅供主动分享使用。订阅和历史快照不能延长房间凭证的生命周期。
    observers: Vec<Weak<Observer>>,
}

#[derive(Default, Clone)]
pub(crate) struct Shared(Arc<Mutex<State>>);

impl Shared {
    fn snapshot(&self) -> Arc<Snapshot> {
        self.0.lock().unwrap().snapshot.clone()
    }

    pub fn publish(&self, snapshot: Snapshot, room: Option<&Arc<LocalRoom>>) {
        let room = room.map(Arc::downgrade).unwrap_or_default();
        self.notify(Some((snapshot, room)), Event::StateChanged)
    }

    pub fn preferences_not_saved(&self) {
        self.notify(None, Event::PreferencesNotSaved)
    }

    fn notify(&self, update: Option<(Snapshot, Weak<LocalRoom>)>, event: Event) {
        let mut state = self.0.lock().unwrap();
        if let Some((snapshot, room)) = update {
            state.snapshot = Arc::new(snapshot);
            state.room = room;
        }
        state.observers.retain(|weak| weak.strong_count() > 0);
        let observers: Vec<_> = state.observers.iter().filter_map(Weak::upgrade).collect();
        drop(state);
        for observer in observers {
            if observer.send.try_send(event.clone()).is_ok() {
                (observer.wake)();
            }
        }
    }
}

pub(crate) enum Request {
    Run(Command, mpsc::SyncSender<Result<(), Error>>),
    Diagnostics(mpsc::SyncSender<crate::Diagnostics>),
    Watch(PeerId, mpsc::SyncSender<Result<crate::VideoReader, Error>>),
    Stop,
}

/// 宿主持有引擎。窗口和页面只持有订阅，销毁订阅不会退出房间。
pub struct Engine {
    commands: tokio::sync::mpsc::Sender<Request>,
    thread: Option<thread::JoinHandle<()>>,
    shared: Shared,
}

impl Engine {
    pub fn new(config: NetworkConfig) -> Result<Self, Error> {
        Self::start(config, audio::Mode::Off)
    }

    pub fn with_audio(config: NetworkConfig) -> Result<Self, Error> {
        Self::start(config, audio::Mode::Native)
    }

    pub(crate) fn start(config: NetworkConfig, mode: audio::Mode) -> Result<Self, Error> {
        Self::launch(config, mode, Store::memory())
    }

    pub fn open(dir: &std::path::Path) -> Result<Self, Error> {
        Self::launch(
            NetworkConfig::load(dir)?,
            audio::Mode::Native,
            Store::open(dir)?,
        )
    }

    pub(crate) fn launch(
        config: NetworkConfig,
        mode: audio::Mode,
        store: Store,
    ) -> Result<Self, Error> {
        let config = config.validate()?;
        let shared = Shared::default();
        let initial = store.profile.initial();
        shared.publish(initial.clone(), None);
        let (commands, rx) = tokio::sync::mpsc::channel(32);
        let notify = shared.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let thread = thread::Builder::new()
            .name("bork-engine".into())
            .spawn(move || {
                runtime.block_on(worker::run(config, mode, notify, rx, store, initial));
                runtime.shutdown_timeout(Duration::from_secs(1));
            })?;
        Ok(Self {
            commands,
            thread: Some(thread),
            shared,
        })
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.shared.snapshot()
    }

    /// wake 只负责唤醒界面线程，不能在引擎线程内同步调用命令。
    pub fn subscribe(&self, wake: impl Fn() + Send + Sync + 'static) -> Subscription {
        let (send, events) = mpsc::sync_channel(1);
        let observer = Arc::new(Observer {
            send,
            wake: Box::new(wake),
        });
        self.shared
            .0
            .lock()
            .unwrap()
            .observers
            .push(Arc::downgrade(&observer));
        Subscription {
            _observer: observer,
            events,
            shared: self.shared.clone(),
        }
    }

    pub fn execute(&self, command: Command) -> Result<(), Error> {
        self.call(|reply| Request::Run(command, reply))?
    }

    /// 打开选择器时确定本次入房身份和接收者。只有明确选择全房时才传入 None。
    pub fn share_file(
        &self,
        room: PeerId,
        peer: Option<PeerId>,
        path: PathBuf,
    ) -> Result<crate::TransferId, Error> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(RoomError::Random)?;
        let id = crate::TransferId(bytes);
        self.execute(Command::OfferFile {
            id,
            room,
            peer,
            path,
        })?;
        Ok(id)
    }

    pub fn share_invite(&self) -> Result<String, Error> {
        // 本次入房的邀请不变，界面无需排队等待引擎线程完成网络发现。
        let room = self.shared.0.lock().unwrap().room.upgrade();
        Ok(room.ok_or(Error::NotJoined)?.share_invite())
    }

    pub fn diagnostics(&self) -> Result<String, Error> {
        self.diagnostic_snapshot().map(|d| d.report())
    }

    pub fn diagnostic_snapshot(&self) -> Result<crate::Diagnostics, Error> {
        self.call(Request::Diagnostics)
    }

    pub fn watch_video(&self, owner: PeerId) -> Result<crate::VideoReader, Error> {
        self.call(|reply| Request::Watch(owner, reply))?
    }

    fn call<T>(&self, request: impl FnOnce(mpsc::SyncSender<T>) -> Request) -> Result<T, Error> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.commands
            .blocking_send(request(tx))
            .map_err(|_| Error::Stopped)?;
        rx.recv().map_err(|_| Error::Stopped)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.commands.blocking_send(Request::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
