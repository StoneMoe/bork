//! 只记录 Bork 自己的事件。第三方 HTTP 和设备日志可能含 Tracker 查询参数或本机路径。
use crate::{AudioStatus, Error, FileStatus, Member, RoomError, RoomSnapshot, Transfer};
use std::{
    collections::VecDeque,
    io::{self, Write},
    sync::{Mutex, Once},
};
use tracing_subscriber::{filter::Targets, prelude::*};

const MAX_EVENTS: usize = 1024;
const MAX_EVENT_BYTES: usize = 1024;

struct RecentLog(Mutex<VecDeque<Box<str>>>);
static LOG: RecentLog = RecentLog(Mutex::new(VecDeque::new()));

impl Write for &RecentLog {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // tracing 的 fmt 层用一次 write_all 提交一条格式化好的 UTF-8 事件。
        let text = str::from_utf8(bytes).map_err(io::Error::other)?.trim_end();
        let entry = if text.len() > MAX_EVENT_BYTES {
            let end = text.floor_char_boundary(MAX_EVENT_BYTES - '…'.len_utf8());
            format!("{}…", &text[..end]).into_boxed_str()
        } else {
            Box::from(text)
        };
        let mut events = self.0.lock().unwrap();
        if events.len() == MAX_EVENTS {
            events.pop_front();
        }
        events.push_back(entry);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn init_logging() {
    // 移动宿主可在同一进程中重建 Client。只安装一次订阅，保留此前的事件。
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let filter = Targets::new().with_target("bork", tracing::Level::TRACE);
        let layer = tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(|| &LOG)
            .with_filter(filter);
        tracing_subscriber::registry().with(layer).init();
        tracing::info!("启动 Bork");
    });
}

pub(crate) fn append_to(report: &mut String) {
    report.push_str("\n\nRecent events\n");
    for event in LOG.0.lock().unwrap().iter() {
        report.push_str(event);
        report.push('\n');
    }
}

// 快照通常只有电平、RTT 或文件进度变化。先比较原位置，成员或传输增减时再查找。
fn corresponding<T>(items: &[T], index: usize, same: impl Fn(&T) -> bool) -> Option<&T> {
    items
        .get(index)
        .filter(|item| same(item))
        .or_else(|| items.iter().find(|item| same(item)))
}

pub(crate) fn room_changed(previous: Option<&RoomSnapshot>, room: &RoomSnapshot) {
    if previous.is_none_or(|old| old.stage != room.stage) {
        tracing::info!(stage = ?room.stage, "房间连接阶段");
    }
    let Some(old) = previous else { return };
    for (index, peer) in old.members.iter().enumerate() {
        if corresponding(&room.members, index, |m| m.id == peer.id).is_none() {
            tracing::info!(peer = %peer.id, "移除房间成员");
        }
    }
    for (index, peer) in room.members.iter().enumerate() {
        let before = corresponding(&old.members, index, |m| m.id == peer.id);
        member_changed(before, peer);
    }
    transfers_changed(&old.transfers, &room.transfers);
}

fn transfers_changed(old: &[Transfer], current: &[Transfer]) {
    for (index, file) in current.iter().enumerate() {
        let before = corresponding(old, index, |f| f.id == file.id);
        let status = transfer_stage(file.status);
        if before.is_none_or(|old| transfer_stage(old.status) != status) {
            tracing::info!(
                transfer = %data_encoding::HEXLOWER.encode(&file.id.0[..4]), peer = %file.peer,
                outgoing = file.outgoing, ?status, bytes = file.transferred, size = file.size,
                "文件传输状态"
            );
        }
    }
}

fn transfer_stage(status: FileStatus) -> FileStatus {
    // 发送端每个数据块都要等一次确认，不能把这些等待当成传输阶段变化。
    match status {
        FileStatus::Waiting => FileStatus::Transferring,
        _ => status,
    }
}

fn member_changed(before: Option<&Member>, peer: &Member) {
    let new_session = before.is_none_or(|old| old.session_id != peer.session_id);
    if let Some(client) = &peer.client
        && (new_session || before.and_then(|m| m.client.as_ref()) != Some(client))
    {
        tracing::info!(peer = %peer.id, version = %client.version,
            screen_codecs = client.supports(bork_core::room::Capability::ScreenCodecs), "协商客户端能力");
    }
    if new_session
        || before
            .is_some_and(|old| old.path != peer.path || old.rtt.is_some() != peer.rtt.is_some())
    {
        tracing::info!(peer = %peer.id, new_session, path = ?peer.path, rtt = ?peer.rtt, "成员连接状态");
    }
    if before.and_then(|old| old.screen) != peer.screen {
        tracing::info!(peer = %peer.id, format = ?peer.screen.map(|s| s.format),
            paused = peer.screen.is_some_and(|s| s.paused), "成员屏幕共享状态");
    }
}

pub(crate) fn audio_changed(old: &AudioStatus, current: &AudioStatus) {
    let failed = current.error.is_some();
    if old.running != current.running
        || old.capture != current.capture
        || old.playback != current.playback
        || old.error.is_some() != failed
    {
        tracing::info!(
            running = current.running,
            capture = current.capture,
            playback = current.playback,
            failed,
            "音频设备状态"
        );
    }
}

pub(crate) fn command_failed(error: &Error) {
    // 命令包含邀请、路径和设备名。只记录可公开的错误分类。
    match error {
        Error::Io(err) => {
            tracing::warn!(kind = ?err.kind(), os_code = err.raw_os_error(), "操作失败")
        }
        Error::Room(RoomError::Invite(reason)) => tracing::warn!(?reason, "房间信息无效"),
        Error::Room(RoomError::Random(_)) => tracing::warn!("无法生成房间凭证或临时身份"),
        Error::File(reason) => tracing::warn!(?reason, "文件操作失败"),
        Error::AlreadyJoined
        | Error::NotJoined
        | Error::InvalidNickname
        | Error::UnknownRoom
        | Error::ScreenUnavailable
        | Error::Sharing
        | Error::Stopped => {
            tracing::warn!(reason = ?error, "操作失败");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_oldest_and_truncates_at_utf8_boundaries() {
        let log = RecentLog(Mutex::new(VecDeque::new()));
        for i in 0..MAX_EVENTS {
            (&log).write_all(i.to_string().as_bytes()).unwrap();
        }
        let long = "中文".repeat(MAX_EVENT_BYTES);
        (&log).write_all(long.as_bytes()).unwrap();
        let events = log.0.lock().unwrap();
        assert_eq!(events.len(), MAX_EVENTS);
        assert_eq!(&*events[0], "1");
        let last = events.back().unwrap();
        assert!(last.len() <= MAX_EVENT_BYTES && last.ends_with('…'));
    }
}
