use crate::{HEXLOWER, transfer_id};
use bork_engine::{
    Command, FileError, FileStatus, Language, Locale, Member, RoomSnapshot, Snapshot, Theme,
    Transfer,
};
use serde::Deserialize;
use serde_json::{Value, json};

// 移动端的共享模型只解析一次业务快照，两端的原生界面直接读取模型。
pub(super) fn snapshot(state: &Snapshot) -> String {
    let recent: Vec<_> = state
        .recent
        .iter()
        .map(|r| json!({"id":r.id.to_string(),"name":r.name}))
        .collect();
    let room = state.room.as_ref().map(|r| room(state, r));
    let audio = &state.audio;
    let settings = &state.settings;
    json!({
        "nickname":state.local.nickname(),
        "muted": state.local.muted,
        "playbackMuted":state.local.playback_muted,
        "language":state.preferences.language,
        "chinese":state.locale==Locale::Chinese,
        "theme":state.preferences.theme,
        "recent":recent,
        "room":room,
        "audio":{
            "running":audio.running,"capture":audio.capture,"playback":audio.playback,"speaking":audio.speaking,
            "level":audio.capture_level,"clipped":audio.clipped,
            "echo":settings.echo,"noise":settings.noise,"normalize":settings.normalize,
            "inputGain":settings.capture_gain,"outputGain":settings.playback_gain,
        },
        "issue":state.network_error.as_ref().map(|_| "network").or(audio.error.as_ref().map(|_| "audio")),
    })
    .to_string()
}

fn room(state: &Snapshot, room: &RoomSnapshot) -> Value {
    let members: Vec<_> = room.members.iter().map(|m| member(state, m)).collect();
    let files: Vec<_> = room.transfers.iter().map(file).collect();
    json!({
        "id":room.id.to_string(),"name":room.name,"stage":format!("{:?}",room.stage),
        "viaTunnel":room.via_tunnel,"members":members,"files":files
    })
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
        "screen":m.screen.map(|s|HEXLOWER.encode(&s.stream)),
        "screenPaused":m.screen.is_some_and(|s|s.paused),
    })
}

fn file(t: &Transfer) -> Value {
    let status = match t.status {
        FileStatus::Preparing => "preparing",
        FileStatus::Offered => "offered",
        FileStatus::Queued => "queued",
        FileStatus::Accepting => "accepting",
        FileStatus::Transferring => "transferring",
        FileStatus::Waiting => "waiting",
        FileStatus::Completed => "completed",
        FileStatus::Rejected => "rejected",
        FileStatus::Canceled => "canceled",
        FileStatus::Failed(_) => "failed",
    };
    json!({
        "id":HEXLOWER.encode(&t.id.0),
        "peer":t.peer.to_string(),
        "outgoing":t.outgoing,
        "name":t.name,
        "status":status,
        "failure":match t.status {
            FileStatus::Failed(error) => Some(failure_code(error)),
            _ => None,
        },
        "size":t.size,
        "transferred":t.transferred,
        "terminal":t.status.terminal(),
    })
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
    Dismiss(String),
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
            Nickname(name) => return Some(Command::SetNickname(name)),
            Mute(yes) => return Some(Command::SetCaptureMuted(yes)),
            PlaybackMute(yes) => return Some(Command::SetPlaybackMuted(yes)),
            SystemLanguage(name) => return Some(Command::SystemLanguage(name)),
            Reject(id) => return Some(Command::RejectFile(transfer_id(&id)?)),
            Cancel(id) => return Some(Command::CancelFile(transfer_id(&id)?)),
            Dismiss(id) => return Some(Command::DismissFile(transfer_id(&id)?)),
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
