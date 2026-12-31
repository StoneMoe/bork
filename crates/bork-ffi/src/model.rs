use crate::{HEXLOWER, transfer_id};
use bork_engine::{
    ChatError, ChatImage, ChatMessage, Command, FileError, FileStatus, Language, Locale, Member,
    PeerId, RoomSnapshot, Snapshot, Theme, Transfer, UpdateRequired,
};
use serde::Deserialize;
use serde_json::{Value, json};

// 移动端的共享模型只解析一次业务快照，两端的原生界面直接读取模型。
pub(super) fn snapshot(state: &Snapshot, include_chat: bool) -> String {
    let recent: Vec<_> = state
        .recent
        .iter()
        .map(|r| json!({"id":r.id.to_string(),"name":r.name}))
        .collect();
    let audio = &state.audio;
    let settings = &state.settings;
    let mut result = json!({
        "nickname":state.local.nickname(),
        "muted": state.local.muted,
        "playbackMuted":state.local.playback_muted,
        "language":state.preferences.language,
        "chinese":state.locale==Locale::Chinese,
        "theme":state.preferences.theme,
        "recent":recent,
        "room":null,
        "audio":{
            "running":audio.running,"capture":audio.capture,"playback":audio.playback,"speaking":audio.speaking,
            "level":audio.capture_level,"clipped":audio.clipped,
            "echo":settings.echo,"noise":settings.noise,"normalize":settings.normalize,
            "inputGain":settings.capture_gain,"outputGain":settings.playback_gain,
        },
        "issue":state.network_error.as_ref().map(|_| "network").or(audio.error.as_ref().map(|_| "audio")),
    });
    if let Some(current) = &state.room {
        // 直接移入房间对象，避免 json! 再复制一次整份聊天记录。
        result["room"] = room(state, current, include_chat);
    }
    result.to_string()
}

fn room(state: &Snapshot, room: &RoomSnapshot, include_chat: bool) -> Value {
    let members: Vec<_> = room.members.iter().map(|m| member(state, m)).collect();
    let files: Vec<_> = room.transfers.iter().map(file).collect();
    let mut result = json!({
        "id":room.id.to_string(),"name":room.name,"stage":format!("{:?}",room.stage),
        "viaTunnel":room.via_tunnel,"members":members,"files":files,
        "chat":null
    });
    if include_chat {
        result["chat"] = Value::Array(room.chat.iter().map(message).collect());
    }
    result
}

fn message(m: &ChatMessage) -> Value {
    // 固定长度的十六进制让移动端按字符串比较已读位置，顺序与核心的 (sequence, author) 一致。
    let id = format!(
        "{:016x}-{}",
        m.sequence,
        HEXLOWER.encode(m.author.as_bytes())
    );
    let (width, height, ready) = m.image.as_ref().map_or((0, 0, true), |image| {
        (image.width, image.height, !image.data.is_empty())
    });
    json!({
        "id":id,"author":m.author.to_string(),"nickname":m.nickname.as_ref(),
        "peer":m.peer.map(|peer| peer.to_string()),
        "sentAt":m.sent_at,"text":m.text.as_ref(),"width":width,"height":height,"ready":ready,
        "file":m.file.map(|id| HEXLOWER.encode(&id.0))
    })
}

// 快照只带图片尺寸和接收状态。宿主显示图片时才从当前房间读取 JPEG。
pub(super) fn chat_image(state: &Snapshot, id: &str) -> Option<Vec<u8>> {
    let (sequence, author) = id.split_once('-')?;
    let sequence = u64::from_str_radix(sequence, 16).ok()?;
    let author = PeerId::from_bytes(HEXLOWER.decode(author.as_bytes()).ok()?.try_into().ok()?)?;
    let message = state
        .room
        .as_ref()?
        .chat
        .iter()
        .find(|m| m.author == author && m.sequence == sequence)?;
    let image = message.image.as_ref()?;
    (!image.data.is_empty()).then(|| image.data.to_vec())
}

fn member(state: &Snapshot, m: &Member) -> Value {
    json!({
        "id":m.id.to_string(),
        "nickname":m.state.nickname(),
        "speaking":state.audio.speakers.contains(&m.id),
        "muted":m.state.muted,
        "playbackMuted":m.state.playback_muted,
        "direct":m.path.direct(),
        "latency":m.rtt.map(|r|r.as_millis().max(1)),
        "updateRequired":m.update_required().map(|update| match update {
            UpdateRequired::Local => "Local",
            UpdateRequired::Peer => "Peer",
        }),
        "screen":m.screen.map(|s|HEXLOWER.encode(&s.stream)),
        "screenPaused":m.screen.is_some_and(|s|s.paused),
    })
}

fn file(t: &Transfer) -> Value {
    let status = match t.status {
        FileStatus::Preparing => "preparing",
        FileStatus::Offered => "offered",
        FileStatus::Queued => "queued",
        FileStatus::WaitingForSource => "waitingForSource",
        FileStatus::Accepting => "accepting",
        FileStatus::Transferring => "transferring",
        FileStatus::Completed => "completed",
        FileStatus::Rejected => "rejected",
        FileStatus::Canceled => "canceled",
        FileStatus::Failed(_) => "failed",
    };
    json!({
        "id":HEXLOWER.encode(&t.id.0),
        "peer":t.peer.to_string(),
        "outgoing":t.outgoing,
        "shared":t.shared,
        "name":t.name,
        "status":status,
        "failure":match t.status {
            FileStatus::Failed(error) => Some(failure_code(error)),
            _ => None,
        },
        "size":t.size,
        "transferred":t.transferred,
        "terminal":t.status.terminal(),
        "retryable":t.can_retry(),
    })
}

pub(super) fn chat_code(error: ChatError) -> &'static str {
    match error {
        ChatError::Invalid => "invalidChat",
        ChatError::Busy => "chatBusy",
        ChatError::Disconnected => "disconnected",
    }
}

fn failure_code(error: FileError) -> &'static str {
    match error {
        FileError::InvalidName => "invalidName",
        FileError::TooLarge => "tooLarge",
        FileError::Busy => "busy",
        FileError::Missing => "missing",
        FileError::Disconnected => "disconnected",
        FileError::Timeout => "timeout",
        FileError::Integrity => "integrity",
        FileError::Exists => "exists",
        FileError::Io => "io",
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", content = "value")]
pub(super) enum Intent {
    Create(String),
    Join(String),
    Rejoin(String),
    Forget(String),
    Leave,
    SendChat {
        room: String,
        peer: Option<String>,
        text: String,
    },
    Nickname(String),
    Mute(bool),
    PlaybackMute(bool),
    Language(Language),
    SystemLanguage(String),
    Theme(Theme),
    Echo(bool),
    Noise(bool),
    Normalize(bool),
    InputGain(u16),
    OutputGain(u16),
    Reject(String),
    Cancel(String),
}

pub(super) fn send_chat(
    room: &str,
    peer: Option<&str>,
    text: String,
    image: Option<ChatImage>,
) -> Option<Command> {
    Some(Command::SendChat {
        room: room.parse().ok()?,
        // 仅没有收件人时进入房间聊天，解析错误不能把私聊变成群发。
        peer: peer.map(str::parse).transpose().ok()?,
        text,
        image,
    })
}

impl Intent {
    pub(super) fn command(self, state: &Snapshot) -> Option<Command> {
        use Intent::*;
        let mut prefs = state.preferences.clone();
        let mut audio = state.settings.clone();
        match self {
            Create(name) => return Some(Command::Create(name.trim().into())),
            Join(link) => return Some(Command::Join(link)),
            Rejoin(id) => return Some(Command::Rejoin(id.parse().ok()?)),
            Forget(id) => return Some(Command::ForgetRoom(id.parse().ok()?)),
            Leave => return Some(Command::Leave),
            SendChat { room, peer, text } => {
                return send_chat(&room, peer.as_deref(), text, None);
            }
            Nickname(name) => return Some(Command::SetNickname(name)),
            Mute(yes) => return Some(Command::SetCaptureMuted(yes)),
            PlaybackMute(yes) => return Some(Command::SetPlaybackMuted(yes)),
            SystemLanguage(name) => return Some(Command::SystemLanguage(name)),
            Reject(id) => return Some(Command::RejectFile(transfer_id(&id)?)),
            Cancel(id) => return Some(Command::CancelFile(transfer_id(&id)?)),
            Language(language) => {
                prefs.language = language;
                return Some(Command::SetPreferences(prefs));
            }
            Theme(theme) => {
                prefs.theme = theme;
                return Some(Command::SetPreferences(prefs));
            }
            Echo(yes) => audio.echo = yes,
            Noise(yes) => audio.noise = yes,
            Normalize(yes) => audio.normalize = yes,
            InputGain(gain) => audio.capture_gain = gain,
            OutputGain(gain) => audio.playback_gain = gain,
        }
        Some(Command::SetAudio(audio))
    }
}
