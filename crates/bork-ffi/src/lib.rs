//! 移动宿主持有一个 Client。重建页面时只替换订阅，系统音频和画面独立于页面存活。
#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
mod android_updates;
mod model;

use bork_engine::{
    ChatImage, ChatMessage, Command, Engine, Error, Event, PeerId, Profile, RoomError, Screen,
    Subscription, TransferId, VideoReader,
};
use bork_update::{Target, Updater};
use data_encoding::HEXLOWER;
use std::{
    path::Path,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};

uniffi::setup_scaffolding!();

// 页面和场景重建时沿用同一次检查。
static UPDATER: OnceLock<Option<Updater>> = OnceLock::new();

// UniFFI 在宿主机生成两端绑定，导出接口必须与目标平台一致。
fn mobile_updater(cache_dir: String) -> Option<Updater> {
    let target = if cfg!(target_os = "ios") {
        Target::Ios
    } else if cfg!(target_os = "android") && option_env!("BORK_ANDROID_DIRECT") == Some("1") {
        Target::Android
    } else {
        return None;
    };
    Updater::new_in(target, || {}, cache_dir.into())
}

#[uniffi::export]
pub fn public_route_uses_tunnel() -> Option<bool> {
    bork_engine::public_route_uses_tunnel()
}

#[uniffi::export]
pub fn update_state(cache_dir: String, action: String) -> Option<String> {
    let updater = UPDATER.get_or_init(|| mobile_updater(cache_dir)).as_ref()?;
    match action.as_str() {
        "check" => updater.check(),
        "download" => updater.download(),
        _ => {}
    }
    Some(serde_json::to_string(&updater.state()).unwrap())
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum ClientError {
    #[error("无法打开本地配置")]
    Open,
    #[error("房间已关闭或目标已离开")]
    Unavailable,
    #[error("文件操作未完成（{code}）")]
    File { code: String },
}

#[derive(uniffi::Object)]
pub struct Client {
    engine: Engine,
}

impl Client {
    fn dispatch(&self, command: Option<Command>) -> Option<String> {
        let Some(command) = command else {
            return Some("unavailable".into());
        };
        self.engine
            .execute(command)
            .err()
            .map(|error| reason(error).to_owned())
    }
}

#[uniffi::export]
impl Client {
    #[uniffi::constructor]
    pub fn new(directory: String, system_language: String) -> Result<Arc<Self>, ClientError> {
        bork_engine::init_logging();
        let engine = Engine::open(Path::new(&directory)).map_err(|_| ClientError::Open)?;
        engine
            .execute(Command::SystemLanguage(system_language))
            .map_err(|_| ClientError::Open)?;
        let client = Arc::new(Self { engine });
        // 系统授权和音频会话由宿主控制。尚未接到宿主确认前不启动录音设备。
        client.audio_session(false, false)?;
        Ok(client)
    }

    pub fn snapshot(&self) -> String {
        model::snapshot(&self.engine.snapshot(), true)
    }

    pub fn subscribe(&self) -> Arc<Updates> {
        Arc::new(Updates {
            input: Mutex::new(UpdateInput {
                subscription: self.engine.subscribe(|| {}),
                chat: None,
            }),
        })
    }

    /// Swift 和 JVM 各转发一次，共享模型统一处理业务错误和本地化。
    pub fn execute(&self, request: String) -> Option<String> {
        let Ok(intent) = serde_json::from_str::<model::Intent>(&request) else {
            return Some("invalidRequest".into());
        };
        self.dispatch(intent.command(&self.engine.snapshot()))
    }

    pub fn send_chat_image(
        &self,
        room: String,
        peer: Option<String>,
        text: String,
        width: u16,
        height: u16,
        data: Vec<u8>,
    ) -> Option<String> {
        let image = ChatImage {
            width,
            height,
            data: data.into(),
        };
        self.dispatch(model::send_chat(&room, peer.as_deref(), text, Some(image)))
    }

    pub fn chat_image(&self, id: String) -> Option<Vec<u8>> {
        model::chat_image(&self.engine.snapshot(), &id)
    }

    pub fn audio_session(&self, active: bool, capture_allowed: bool) -> Result<(), ClientError> {
        self.engine
            .execute(Command::AudioSession {
                active,
                capture_allowed,
            })
            .map_err(|_| ClientError::Unavailable)
    }

    pub fn share_invite(&self) -> Option<String> {
        self.engine.share_invite().ok()
    }

    pub fn invite_qr(&self, link: String) -> Vec<u8> {
        bork_engine::invite_qr(&link)
    }

    pub fn invite_name(&self, link: String) -> Option<String> {
        bork_engine::invite_name(&link)
    }

    pub fn diagnostics(&self) -> Result<String, ClientError> {
        self.engine
            .diagnostics()
            .map_err(|_| ClientError::Unavailable)
    }

    /// 仅供平台的文件选择器调用。路径指向用户选中的本地文件或宿主创建的临时副本。
    pub fn share_file(
        &self,
        room: String,
        peer: Option<String>,
        path: String,
    ) -> Result<String, ClientError> {
        let room = room.parse().map_err(|_| ClientError::Unavailable)?;
        // 只有明确省略收件人才发给全房。无效的定向收件人必须中止发送。
        let peer = peer
            .as_deref()
            .map(str::parse)
            .transpose()
            .map_err(|_| ClientError::Unavailable)?;
        self.engine
            .share_file(room, peer, path.into())
            .map(|id| HEXLOWER.encode(&id.0))
            .map_err(file_error)
    }

    pub fn accept_file(
        &self,
        room: String,
        transfer: String,
        path: String,
    ) -> Result<(), ClientError> {
        let room = room.parse().map_err(|_| ClientError::Unavailable)?;
        let id = transfer_id(&transfer).ok_or(ClientError::Unavailable)?;
        self.engine
            .execute(Command::AcceptFile {
                room,
                id,
                path: path.into(),
                mode: bork_engine::SaveMode::Create,
            })
            .map_err(file_error)
    }

    /// 房间文件下载失败或取消后仍保留气泡。新下载可能在旧快照交给宿主前就已开始。
    pub fn download_stopped(&self, transfer: String) -> bool {
        use bork_engine::FileStatus;
        let Some(id) = transfer_id(&transfer) else {
            return false;
        };
        self.engine.snapshot().room.as_ref().is_some_and(|room| {
            room.transfers.iter().any(|file| {
                file.id == id && matches!(file.status, FileStatus::Failed(_) | FileStatus::Offered)
            })
        })
    }

    pub fn watch_video(&self, peer: String) -> Result<Arc<VideoStream>, ClientError> {
        let id = peer
            .parse::<PeerId>()
            .map_err(|_| ClientError::Unavailable)?;
        let reader = self
            .engine
            .watch_video(id)
            .map_err(|_| ClientError::Unavailable)?;
        Ok(Arc::new(VideoStream {
            input: Mutex::new(VideoInput {
                reader,
                screen: None,
                generation: 0,
                rejected: false,
            }),
        }))
    }
}

fn transfer_id(raw: &str) -> Option<TransferId> {
    Some(TransferId(
        HEXLOWER.decode(raw.as_bytes()).ok()?.try_into().ok()?,
    ))
}

fn file_error(error: Error) -> ClientError {
    ClientError::File {
        code: reason(error).into(),
    }
}

fn reason(error: Error) -> &'static str {
    use bork_engine::FileError;
    match error {
        Error::Room(RoomError::Invite(bork_engine::InviteError::InvalidName)) => "invalidName",
        Error::Room(RoomError::Invite(_)) => "invalidInvite",
        Error::InvalidNickname => "invalidNickname",
        Error::Chat(issue) => model::chat_code(issue),
        Error::File(FileError::Disconnected) => "disconnected",
        Error::File(_) => "file",
        Error::Io(_) => "network",
        _ => "unavailable",
    }
}

#[derive(uniffi::Object)]
pub struct Updates {
    input: Mutex<UpdateInput>,
}

struct UpdateInput {
    subscription: Subscription,
    chat: Option<(PeerId, Weak<Vec<ChatMessage>>)>, // 离房后订阅不保留聊天内容。
}

impl UpdateInput {
    fn snapshot(&mut self) -> String {
        let state = self.subscription.snapshot();
        let chat = state
            .room
            .as_ref()
            .map(|room| (room.id, Arc::downgrade(&room.chat)));
        // 语音状态频繁变化。只有本订阅已经交付过同一份聊天时，才让宿主沿用上一份。
        let unchanged = matches!(
            (&self.chat, &chat),
            (Some((id, previous)), Some((room, current))) if id == room && previous.ptr_eq(current)
        );
        self.chat = chat;
        model::snapshot(&state, !unchanged)
    }
}

#[derive(uniffi::Record)]
pub struct Change {
    pub snapshot: String,
    pub warning: Option<String>,
}

#[uniffi::export]
impl Updates {
    /// 必须在宿主的工作线程调用。合并积压的变更，超时后宿主可以取消订阅。
    pub fn wait(&self, timeout_ms: u32) -> Option<Change> {
        let mut input = self.input.lock().unwrap();
        let subscription = &input.subscription;
        let mut event = subscription.wait(Duration::from_millis(timeout_ms.into()))?;
        let mut warning = None;
        loop {
            if let Event::PreferencesNotSaved = event {
                warning = Some("preferencesNotSaved".into());
            }
            let Some(next) = subscription.try_recv() else {
                break;
            };
            event = next;
        }
        Some(Change {
            snapshot: input.snapshot(),
            warning,
        })
    }
}

#[derive(uniffi::Object)]
pub struct VideoStream {
    input: Mutex<VideoInput>,
}

struct VideoInput {
    reader: VideoReader,
    screen: Option<Screen>,
    generation: u32, // 只在这个播放器内标识换流，不把房间里的流标识传给宿主。
    rejected: bool,
}

impl VideoInput {
    fn accept(&mut self, screen: Screen) -> bool {
        if self.screen.map(|s| s.stream) != Some(screen.stream) {
            self.generation = self.generation.wrapping_add(1);
            self.screen = Some(screen);
            self.rejected = false;
        }
        // 已退回协商时，队列里可能还有旧解码器的残留帧。
        !self.rejected
    }
}

#[derive(uniffi::Enum)]
pub enum VideoCodec {
    H264,
    Hevc,
    Av1,
}

// 宿主只上报路径与结果，不接收可能含用户内容的系统错误文本。
#[derive(Debug, uniffi::Enum)]
pub enum DecoderEvent {
    Hardware,
    Software,
    System,
    Retry,
    Failed,
}

#[derive(uniffi::Record)]
pub struct Frame {
    pub generation: u32,
    pub codec: VideoCodec,
    pub unit: u32,
    pub key: bool,
    pub width: u16,
    pub height: u16,
    pub coded_width: u16, // 共享窗口缩放或居中时，解码器需要的画布可能大于显示区域。
    pub coded_height: u16,
    pub timestamp_us: u64,
    pub av1_config: Option<Vec<u8>>, // iOS 的 AV1 关键帧需要 av1C，Android 直接读取帧内的序列头。
    pub data: Vec<u8>,               // H.264 和 HEVC 使用 Annex B，AV1 使用带长度的 OBU。
}

#[uniffi::export]
impl VideoStream {
    pub fn set_codecs(&self, hevc: bool, av1: bool) {
        tracing::info!(hevc, av1, "移动端共享硬解能力");
        self.input.lock().unwrap().reader.set_codecs(hevc, av1);
    }

    pub fn decoder_event(&self, event: DecoderEvent, generation: u32) {
        let mut input = self.input.lock().unwrap();
        let Some(screen) = input.screen else { return };
        if input.generation != generation || input.rejected {
            return;
        }
        tracing::info!(?event, generation, format = ?screen.format, "移动端共享解码状态");
        if matches!(event, DecoderEvent::Failed) && !screen.format.profile.is_h264() {
            input.reader.reject_codec(screen);
            input.rejected = true;
        }
    }

    pub fn next_frame(&self, timeout_ms: u32) -> Result<Option<Frame>, ClientError> {
        use std::sync::mpsc::RecvTimeoutError;
        let timeout = Duration::from_millis(timeout_ms.into());
        let mut input = self.input.lock().unwrap();
        let frame = match input.reader.recv_timeout(timeout) {
            Ok(frame) => frame,
            Err(RecvTimeoutError::Timeout) => return Ok(None),
            Err(RecvTimeoutError::Disconnected) => return Err(ClientError::Unavailable),
        };
        if !input.accept(frame.screen) {
            return Ok(None);
        }
        let generation = input.generation;
        drop(input);
        let meta = frame.chunk.meta;
        let codec = match frame.screen.format.profile {
            Profile::Baseline | Profile::Main => VideoCodec::H264,
            Profile::Hevc => VideoCodec::Hevc,
            Profile::Av1 => VideoCodec::Av1,
        };
        let av1_config = match codec {
            VideoCodec::Av1 if cfg!(target_os = "ios") && meta.key => {
                bork_engine::av1_config(&frame.chunk.data)
            }
            _ => None,
        };
        Ok(Some(Frame {
            generation,
            codec,
            unit: frame.unit,
            key: meta.key,
            width: meta.width,
            height: meta.height,
            coded_width: frame.screen.format.width,
            coded_height: frame.screen.format.height,
            timestamp_us: meta.timestamp,
            av1_config,
            data: frame.chunk.data.into(),
        }))
    }
}
