//! 传输协议只持有进度、摘要和会话关系。文件路径和打开的句柄留给宿主。
use super::*;
use bytes::{Buf, BufMut};
mod download;
mod pieces;
mod shared;
mod upload;
use pieces::*;
mod wire;
use wire::Control;

pub const BLOCK: usize = 32 * 1024;
pub const PIECE: usize = 8 * BLOCK;
// 最初一块等写入确认时，还可以同时发送和预读后续两块。
const INITIAL_WINDOW: usize = 3 * BLOCK;
pub const MAX_FILE_BYTES: u64 = 1 << 30;
const MAX_TASKS: usize = 32;
const BLOCK_TIMEOUT: u64 = 120;
// 多人平分最小文件额度时，一个块可能超过两分钟。即使仍有新分片也限制总时长。
const BLOCK_LIMIT: u64 = 2 * BLOCK_TIMEOUT;

fn stalled(
    now: Instant,
    updated: Instant,
    progress: Option<Instant>,
    idle: u64,
    limit: u64,
) -> bool {
    let last = progress.unwrap_or(updated).max(updated);
    now - last >= Duration::from_secs(idle) || now - updated >= Duration::from_secs(limit)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TransferId(pub [u8; 16]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileError {
    InvalidName,
    TooLarge,
    Busy,
    Missing,
    Disconnected,
    Timeout,
    Integrity,
    Exists,
    Io,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Preparing,
    Offered,
    Queued, // 接收者已选定保存位置，正在等同一发送者的上一个文件传完。
    Accepting,
    WaitingForSource,
    Transferring,
    Completed,
    Rejected,
    Canceled,
    Failed(FileError),
}

impl FileStatus {
    fn uses_data_channel(self) -> bool {
        matches!(self, Self::Accepting | Self::Transferring)
    }

    pub fn terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Rejected | Self::Canceled | Self::Failed(_)
        )
    }
}

#[derive(Clone, Debug)]
pub struct Transfer {
    pub id: TransferId,
    pub peer: PeerId,
    pub outgoing: bool,
    pub shared: bool,  // 分享给全房间。定向提议始终为 false。
    pub sharing: bool, // 本机正在为房间提供已校验的副本。
    pub name: String,
    pub status: FileStatus,
    pub size: u64,
    pub transferred: u64,
    pub digest: [u8; 32],
}

pub enum FileCommand {
    Offer {
        id: TransferId,
        peer: Option<PeerId>,
        name: String,
        sent_at: i64,
    },
    Accept(TransferId),
    Reject(TransferId),
    Cancel(TransferId),
}

#[derive(Debug)]
pub enum FileIo {
    Hash {
        share: bool,
    },
    Create {
        share: bool,
    },
    Read {
        offset: u64,
        len: usize,
    },
    ReadShared {
        source: TransferId,
        offset: u64,
        len: usize,
    },
    ReadManifest {
        source: TransferId,
    },
    WritePiece {
        offset: u64,
        data: Bytes,
        expected: [u8; 32],
    },
    Write(Bytes),
    Finalize([u8; 32]),
    Close,
}

pub enum FileResult {
    Hashed {
        size: u64,
        digest: [u8; 32],
        root: [u8; 32],
    },
    Manifest(Bytes),
    Created,
    Read(Bytes),
    Written,
    Saved,
}

fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name.len() <= 255
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

impl Transfer {
    pub fn can_retry(&self) -> bool {
        self.shared
            && !self.outgoing
            && matches!(
                self.status,
                FileStatus::Failed(
                    FileError::Io
                        | FileError::Exists
                        | FileError::Integrity
                        | FileError::Busy
                        | FileError::Timeout
                )
            )
    }

    fn needs_task(&self) -> bool {
        !self.status.terminal() && !(self.shared && self.status == FileStatus::Offered)
    }

    fn block_size(&self, offset: u64) -> usize {
        (self.size - offset).min(BLOCK as u64) as usize
    }
}

enum Record {
    Card(ChatMessage),
    Upload(TransferId), // 对方确认下载后才创建的传输，引用本机公开的文件。
}

pub(super) struct SharedFile {
    proposal: Bytes, // 新会话建立时补发，和聊天历史分别保留。
    size: u64,
    digest: [u8; 32],
    replicas: BTreeSet<PeerId>, // 其他成员亲自公告的副本。只用于决定回收顺序。
    last_used: Instant,
}

pub(super) struct Entry {
    info: Transfer,
    record: Record,
    root: [u8; 32], // 房间文件的分块摘要清单由提议绑定。
    sources: BTreeMap<PeerId, Pieces>,
    download: Option<Box<Download>>,
    working: bool,
    updated: Instant,
    sent: u64, // 发送窗口上界是已确认的偏移加窗口大小，sent 指向下一个待读块。
    pending: BTreeMap<u64, Bytes>, // 先收齐的后续块，等待前面的块写入。
}

impl Entry {
    fn new(now: Instant, info: Transfer, record: Record) -> Self {
        Self {
            info,
            record,
            root: [0; 32],
            sources: BTreeMap::new(),
            download: None,
            working: false,
            updated: now,
            sent: 0,
            pending: BTreeMap::new(),
        }
    }

    // 私聊和单个上传直接用任务编号。房间下载的气泡编号不能用于控制任一条连接。
    fn wire_id(&self) -> Option<TransferId> {
        (!self.info.shared || matches!(self.record, Record::Upload(_))).then_some(self.info.id)
    }

    pub(super) fn card(&self) -> Option<&ChatMessage> {
        match &self.record {
            Record::Card(message) => Some(message),
            Record::Upload(_) => None,
        }
    }

    pub(super) fn keep_card(&self, cutoff: chat::Id) -> bool {
        self.info.needs_task() || self.card().is_none_or(|card| card.id() > cutoff)
    }

    fn change(&mut self, now: Instant, status: FileStatus, out: &mut Actions) {
        // 快速传输时合并进度刷新。开始校验、完成和失败等状态仍立即发布。
        if self.info.status == status
            && self.info.transferred < self.info.size
            && now - self.updated < Duration::from_millis(100)
        {
            return;
        }
        self.updated = now;
        self.info.status = status;
        if self.card().is_some() {
            out.push(Action::Changed);
        }
    }

    fn request(&mut self, job: FileIo, out: &mut Actions) {
        self.working = true;
        out.push(Action::FileIo(self.info.id, job));
    }

    fn window_end(&self, bytes: usize) -> u64 {
        self.info.size.min(self.info.transferred + bytes as u64)
    }

    fn read_next(&mut self, rate: usize, out: &mut Actions) {
        // 网络分片大小在入队时确定。窄带和刚起步时少读几块，避免升速后仍要发大量小包。
        // 发完首块还剩 64 KiB。往返约 300 ms 时，再快就可能在收到写入确认前发完这两块。
        let window = if rate >= 224_000 {
            PIECE
        } else {
            INITIAL_WINDOW
        };
        if !self.working && self.sent < self.window_end(window) {
            let len = self.info.block_size(self.sent);
            let job = match self.record {
                Record::Card(_) => FileIo::Read {
                    offset: self.sent,
                    len,
                },
                Record::Upload(source) => FileIo::ReadShared {
                    source,
                    offset: self.sent,
                    len,
                },
            };
            self.request(job, out);
        }
    }

    fn block_offset(&self, data: &mut Bytes) -> Option<u64> {
        let next = self.info.transferred;
        let offset = u64::from(data.try_get_u32().ok()?);
        ((next..self.window_end(PIECE)).contains(&offset)
            && offset.is_multiple_of(BLOCK as u64)
            && data.len() == self.info.block_size(offset))
        .then_some(offset)
    }

    fn receive_block(&mut self, mut data: Bytes, out: &mut Actions) {
        if self.info.outgoing || self.info.status != FileStatus::Transferring {
            return;
        }
        let Some(offset) = self.block_offset(&mut data) else {
            return;
        };
        if offset > self.info.transferred {
            self.pending.entry(offset).or_insert(data);
        } else if !self.working {
            self.request(FileIo::Write(data), out);
        }
    }

    fn expired(&self, now: Instant, progress: Option<Instant>) -> bool {
        if self.working || self.info.status.terminal() {
            return false;
        }
        match self.info.status {
            FileStatus::Queued if !self.info.outgoing => false,
            FileStatus::Offered if self.info.shared => false,
            FileStatus::Offered => now - self.updated >= Duration::from_secs(600),
            FileStatus::Transferring => {
                // 清单还没有正文范围。发送端按最大清单给出硬上限，停传仍按单块超时处理。
                let limit = if matches!(self.record, Record::Upload(_)) && self.info.size == 0 {
                    manifest_limit(MAX_FILE_BYTES)
                } else {
                    BLOCK_LIMIT
                };
                stalled(now, self.updated, progress, BLOCK_TIMEOUT, limit)
            }
            _ => now - self.updated >= Duration::from_secs(BLOCK_TIMEOUT),
        }
    }
}

impl Room {
    pub fn transfers(&self) -> impl Iterator<Item = &Transfer> {
        self.files
            .iter()
            .filter(|e| e.card().is_some())
            .map(|e| &e.info)
    }

    fn transfer(&self, id: TransferId) -> Option<usize> {
        self.files
            .iter()
            .position(|e| e.info.id == id && !e.info.status.terminal())
    }

    fn file_id_used(&self, id: TransferId) -> bool {
        id.0 == [0; 16]
            || self.file_sources.contains_key(&id)
            || self.files.iter().any(|e| {
                e.info.id == id
                    || e.download
                        .as_ref()
                        .is_some_and(|d| d.requests.iter().any(|r| r.wire == Some(id)))
            })
    }

    fn insert_file(
        &mut self,
        info: Transfer,
        card: ChatMessage,
        out: &mut Actions,
    ) -> Result<usize, FileError> {
        if self.file_id_used(info.id) {
            return Err(FileError::Busy);
        }
        if info.needs_task() && self.file_tasks_full() {
            // 满额时结束对端的新提议，避免发送者一直等到超时。接收者没有主动拒绝。
            if !info.outgoing && !info.shared {
                let cancel = Control::Cancel.message(info.id);
                self.queue_file(info.peer, Channel::FileControl, cancel);
            }
            return Err(FileError::Busy);
        }
        if !info.needs_task() && self.chat.evicted(&card) {
            return Err(FileError::Missing);
        }
        let id = info.id;
        self.files
            .push(Entry::new(self.now, info, Record::Card(card)));
        self.chat.files_changed();
        self.trim_chat();
        if self.files.last().is_none_or(|entry| entry.info.id != id) {
            return Err(FileError::Missing);
        }
        out.push(Action::Changed);
        Ok(self.files.len() - 1)
    }

    fn file_tasks_full(&self) -> bool {
        // 接力读取按请求成员独立调度。已保存的文件和待下载的房间文件不占收发名额。
        self.transfers().filter(|info| info.needs_task()).count() >= MAX_TASKS
    }

    pub fn file_command(
        &mut self,
        now: Instant,
        command: FileCommand,
        out: &mut Vec<Action>,
    ) -> Result<(), FileError> {
        self.now = now;
        match command {
            FileCommand::Offer {
                id,
                peer,
                name,
                sent_at,
            } => self.offer_file(id, peer, name, sent_at, out),
            FileCommand::Accept(id) => self.answer(id, true, out),
            FileCommand::Reject(id) => self.answer(id, false, out),
            FileCommand::Cancel(id) => self.cancel_file(id, out),
        }
    }

    fn cancel_file(&mut self, id: TransferId, out: &mut Actions) -> Result<(), FileError> {
        let index = self.transfer(id).ok_or(FileError::Missing)?;
        self.control_file(index, Control::Cancel);
        // 取消一次下载不撤销全房提议，稍后可以重新选择保存位置。
        let info = &self.files[index].info;
        let status = if info.shared && !info.outgoing {
            FileStatus::Offered
        } else {
            FileStatus::Canceled
        };
        self.finish_file(index, status, out);
        Ok(())
    }

    fn offer_file(
        &mut self,
        id: TransferId,
        peer: Option<PeerId>,
        name: String,
        sent_at: i64,
        out: &mut Actions,
    ) -> Result<(), FileError> {
        if let Some(target) = peer {
            self.link(target).ok_or(FileError::Disconnected)?;
        }
        if !valid_name(&name) {
            return Err(FileError::InvalidName);
        }
        let info = Transfer {
            id,
            peer: peer.unwrap_or(self.local),
            outgoing: true,
            shared: peer.is_none(),
            sharing: false,
            name,
            status: FileStatus::Preparing,
            size: 0,
            transferred: 0,
            digest: [0; 32],
        };
        let card = ChatMessage {
            file: Some(id),
            peer,
            ..self.new_message(sent_at)
        };
        let i = self.insert_file(info, card, out)?;
        self.files[i].request(
            FileIo::Hash {
                share: peer.is_none(),
            },
            out,
        );
        Ok(())
    }

    fn answer(&mut self, id: TransferId, accept: bool, out: &mut Actions) -> Result<(), FileError> {
        let i = self
            .files
            .iter()
            .position(|e| {
                e.info.id == id
                    && !e.info.outgoing
                    && (e.info.status == FileStatus::Offered || e.info.can_retry())
            })
            .ok_or(FileError::Missing)?;
        let info = &self.files[i].info;
        if !accept && info.shared {
            return Err(FileError::Missing);
        }
        if !accept {
            self.control_file(i, Control::Reject);
            self.finish_file(i, FileStatus::Rejected, out);
            return Ok(());
        }
        if info.shared {
            if self.file_tasks_full() {
                return Err(FileError::Busy);
            }
            self.begin_download(i, out)?;
            return Ok(());
        }
        self.link(info.peer).ok_or(FileError::Disconnected)?;
        if self.file_channel_busy(info.peer, false) {
            self.notify_file(i, Control::Queued)?;
            self.files[i].change(self.now, FileStatus::Queued, out);
        } else {
            self.files[i].change(self.now, FileStatus::Accepting, out);
        }
        self.files[i].request(FileIo::Create { share: false }, out);
        Ok(())
    }

    fn file_channel_busy(&self, peer: PeerId, outgoing: bool) -> bool {
        self.files.iter().any(|e| {
            if e.info.shared && !e.info.outgoing {
                // 气泡的 peer 只用来显示来源。正在关闭的下载可能已经释放所有请求。
                return !outgoing && e.download.as_ref().is_some_and(|d| d.request_from(peer));
            }
            e.info.peer == peer && e.info.outgoing == outgoing && e.info.status.uses_data_channel()
        })
    }

    fn destination_ready(&mut self, i: usize, out: &mut Actions) -> Result<(), FileError> {
        let e = &self.files[i];
        if e.download.is_some() {
            self.schedule(i, None, out);
            return Ok(());
        }
        if !e.working && e.info.status != FileStatus::Queued {
            let accept = Control::Accept.message(e.info.id);
            if !self.request_file_data(e.info.peer, e.info.id, accept) {
                return Err(FileError::Busy);
            }
            self.after_write(i, out);
        }
        Ok(())
    }

    fn start_next_receive(&mut self, peer: PeerId, out: &mut Actions) {
        // 短暂失联时也要把已确认的私聊接收请求排入原会话，路径恢复后由可靠通道发出。
        if !self.peers.get(&peer).is_some_and(Peer::ready) || self.file_channel_busy(peer, false) {
            return;
        }
        // 私聊只能从指定成员下载，优先让它使用刚释放的通道。
        let next = self
            .files
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                !e.info.outgoing
                    && e.info.status == FileStatus::Queued
                    && (if e.info.shared {
                        e.sources.contains_key(&peer)
                    } else {
                        e.info.peer == peer
                    })
            })
            .min_by_key(|(_, e)| (e.info.shared, e.updated));
        if let Some((i, _)) = next {
            if self.files[i].info.shared {
                self.schedule(i, None, out);
                return;
            }
            self.files[i].change(self.now, FileStatus::Accepting, out);
            if let Err(problem) = self.destination_ready(i, out) {
                self.finish_file(i, FileStatus::Failed(problem), out);
            }
        }
    }

    fn queue_file(&mut self, id: PeerId, channel: Channel, data: Bytes) -> bool {
        let Some(peer) = self.peers.get_mut(&id).filter(|p| p.ready()) else {
            return false;
        };
        self.next_reliable = Some(self.now);
        if channel == Channel::FileData {
            peer.reliable
                .queue_bulk(channel, data, self.bulk_budget.payload(self.fanout.len()))
        } else {
            peer.reliable.queue(channel, data)
        }
    }

    fn request_file_data(&mut self, peer: PeerId, id: TransferId, message: Bytes) -> bool {
        if !self.queue_file(peer, Channel::FileControl, message) {
            return false;
        }
        self.peers.get_mut(&peer).unwrap().reliable.expect_file(id);
        true
    }

    fn file_progress(&self, peer: PeerId, outgoing: bool) -> Option<Instant> {
        self.peers.get(&peer)?.reliable.file_progress(outgoing)
    }

    fn control_file(&mut self, i: usize, kind: Control) -> bool {
        let Some(id) = self.files[i].wire_id() else {
            return false;
        };
        self.queue_file(
            self.files[i].info.peer,
            Channel::FileControl,
            kind.message(id),
        )
    }

    pub(super) fn receive_file(
        &mut self,
        peer: PeerId,
        channel: Channel,
        mut msg: Bytes,
        out: &mut Actions,
    ) {
        if channel == Channel::FileData {
            let Some(id) = TransferId::read(&mut msg) else {
                return;
            };
            if let Some(i) = self.wire_transfer(peer, id) {
                self.files[i].receive_block(msg, out);
            } else if let Some((i, slot)) = self.piece_request(peer, id) {
                self.receive_piece(i, slot, msg, out);
            }
            return;
        }
        let original = msg.clone();
        let Some(kind) = Control::read(&mut msg) else {
            return;
        };
        let Some(id) = TransferId::read(&mut msg) else {
            return;
        };
        if kind == Control::Share
            && let Some(local) = self.file_sources.get_mut(&id)
        {
            if local.proposal == original {
                local.replicas.insert(peer);
            }
            return;
        }
        match kind {
            Control::Offer | Control::Share => self.receive_proposal(peer, id, kind, msg, out),
            Control::Have => self.receive_have(peer, id, msg, out),
            Control::Fetch => self.serve_shared(peer, id, msg, out),
            Control::Withdraw if msg.is_empty() => self.remove_source(peer, id, out),
            _ if msg.is_empty() => {
                if let Some(i) = self.wire_transfer(peer, id) {
                    self.receive_control(i, kind, out);
                } else if kind == Control::Cancel
                    && let Some((i, slot)) = self.piece_request(peer, id)
                {
                    self.reject_request(i, slot, FileError::Busy, out);
                }
            }
            _ => {}
        }
    }

    fn wire_transfer(&self, peer: PeerId, id: TransferId) -> Option<usize> {
        self.files.iter().position(|e| {
            e.wire_id() == Some(id) && e.info.peer == peer && !e.info.status.terminal()
        })
    }

    fn receive_proposal(
        &mut self,
        peer: PeerId,
        id: TransferId,
        kind: Control,
        msg: Bytes,
        out: &mut Actions,
    ) {
        let Some(offer) = wire::offer(peer, id, kind == Control::Share, msg) else {
            return;
        };
        if offer.info.shared {
            self.add_source(offer, out);
        } else {
            let _ = self.insert_file(offer.info, offer.card, out);
        }
    }

    fn receive_control(&mut self, i: usize, kind: Control, out: &mut Actions) {
        let t = &self.files[i].info;
        use FileStatus::*;
        match (kind, t.outgoing, t.status) {
            (Control::Accept, true, Offered | Queued) => self.start_sending(i, out),
            (Control::Reject, true, Offered) => self.finish_file(i, Rejected, out),
            (Control::IntegrityError, _, Transferring) if !t.shared => {
                self.finish_file(i, Failed(FileError::Integrity), out)
            }
            (Control::Cancel, _, _) => self.finish_file(i, Canceled, out),
            (Control::Ack, true, Transferring) => self.ack_block(i, out),
            (Control::Queued, true, Offered) => self.files[i].change(self.now, Queued, out),
            _ => {}
        }
    }

    fn start_sending(&mut self, i: usize, out: &mut Actions) {
        let info = &self.files[i].info;
        if self.file_channel_busy(info.peer, true) {
            self.control_file(i, Control::Cancel);
            self.finish_file(i, FileStatus::Failed(FileError::Busy), out);
            return;
        }
        let e = &mut self.files[i];
        e.change(self.now, FileStatus::Transferring, out);
        e.read_next(self.bulk_budget.rate, out);
    }

    fn ack_block(&mut self, i: usize, out: &mut Actions) {
        // 块确认由有序可靠通道交付。后续块仍可能在途，不能清空正文通道。
        let e = &mut self.files[i];
        let t = &mut e.info;
        if t.size != 0 && t.transferred >= e.sent {
            return;
        }
        t.transferred += t.block_size(t.transferred) as u64;
        if t.transferred == t.size {
            self.finish_file(i, FileStatus::Completed, out);
        } else {
            e.change(self.now, FileStatus::Transferring, out);
            e.read_next(self.bulk_budget.rate, out);
        }
    }

    pub(super) fn file_result(
        &mut self,
        id: TransferId,
        result: Result<FileResult, FileError>,
        out: &mut Actions,
    ) {
        let Some(i) = self.transfer(id).filter(|&i| self.files[i].working) else {
            return;
        };
        self.files[i].working = false;
        if matches!(result, Err(FileError::Integrity)) && self.bad_piece(i, out) {
            return;
        }
        if let Err(problem) = result.and_then(|reply| self.advance_file(i, reply, out)) {
            if let Record::Upload(source) = self.files[i].record
                && matches!(
                    problem,
                    FileError::Io | FileError::Integrity | FileError::Missing
                )
            {
                self.withdraw_source(source, out);
                return;
            }
            // 本机能在发出变化的块之前发现文件已改写。让定向接收者也看到校验失败。
            let reason = if problem == FileError::Integrity && !self.files[i].info.shared {
                Control::IntegrityError
            } else {
                Control::Cancel
            };
            self.control_file(i, reason);
            self.finish_file(i, FileStatus::Failed(problem), out);
        }
    }

    fn advance_file(
        &mut self,
        i: usize,
        reply: FileResult,
        out: &mut Actions,
    ) -> Result<(), FileError> {
        use FileResult::*;
        match reply {
            Hashed { size, digest, root } => {
                self.files[i].root = root;
                self.publish_offer(i, size, digest, out)
            }
            Manifest(bytes) => self.send_manifest(i, bytes),
            Created => self.destination_ready(i, out),
            Read(data) => self.send_block(i, data, out),
            Written if self.files[i].download.is_some() => {
                self.piece_written(i, out);
                Ok(())
            }
            Written => self.block_written(i, out),
            Saved => {
                // 原子保存成功后，对端掉线也不应把本机已保存的文件标记为失败。
                self.control_file(i, Control::Ack);
                if self.files[i].info.shared {
                    // 接力空间不足不影响接收者已保存的文件。
                    let _ = self.provide_file(i, out);
                }
                self.finish_file(i, FileStatus::Completed, out);
                Ok(())
            }
        }
    }

    fn publish_offer(
        &mut self,
        i: usize,
        size: u64,
        digest: [u8; 32],
        out: &mut Actions,
    ) -> Result<(), FileError> {
        if size > MAX_FILE_BYTES {
            return Err(FileError::TooLarge);
        }
        let entry = &mut self.files[i];
        entry.info.size = size;
        entry.info.digest = digest;
        if entry.info.shared {
            self.provide_file(i, out)?;
            self.finish_file(i, FileStatus::Completed, out);
            return Ok(());
        }
        let peer = entry.info.peer;
        let proposal = entry.proposal(&[]);
        if !self.queue_file(peer, Channel::FileControl, proposal) {
            return Err(FileError::Busy);
        }
        self.files[i].change(self.now, FileStatus::Offered, out);
        Ok(())
    }

    fn block_written(&mut self, i: usize, out: &mut Actions) -> Result<(), FileError> {
        let entry = &mut self.files[i];
        let t = &mut entry.info;
        t.transferred += t.block_size(t.transferred) as u64;
        if t.transferred < t.size {
            self.notify_file(i, Control::Ack)?;
        }
        self.after_write(i, out);
        Ok(())
    }

    fn notify_file(&mut self, i: usize, kind: Control) -> Result<(), FileError> {
        self.control_file(i, kind)
            .then_some(())
            .ok_or(FileError::Busy)
    }

    fn send_block(&mut self, i: usize, data: Bytes, out: &mut Actions) -> Result<(), FileError> {
        let e = &self.files[i];
        let t = &e.info;
        if data.len() != t.block_size(e.sent) {
            return Err(FileError::Io);
        }
        let mut msg = Vec::with_capacity(20 + data.len());
        msg.extend_from_slice(&t.id.0);
        msg.put_u32(e.sent as u32);
        msg.extend_from_slice(&data);
        if !self.queue_file(t.peer, Channel::FileData, msg.into()) {
            return Err(FileError::Busy);
        }
        let e = &mut self.files[i];
        e.sent += data.len() as u64;
        e.read_next(self.bulk_budget.rate, out);
        Ok(())
    }

    fn after_write(&mut self, i: usize, out: &mut Actions) {
        let e = &mut self.files[i];
        e.change(self.now, FileStatus::Transferring, out);
        if e.info.transferred == e.info.size {
            e.request(FileIo::Finalize(e.info.digest), out);
        } else if let Some(data) = e.pending.remove(&e.info.transferred) {
            e.request(FileIo::Write(data), out);
        }
    }

    fn finish_file(&mut self, i: usize, status: FileStatus, out: &mut Actions) {
        let room_download = self.files[i].download.is_some();
        if room_download {
            self.close_download(i, out);
        }
        let e = &mut self.files[i];
        let active = !room_download && e.info.status.uses_data_channel();
        if active && let Some(peer) = self.peers.get_mut(&e.info.peer) {
            peer.reliable.discard_file(e.info.outgoing);
            self.next_reliable = Some(self.now);
        }
        let status = if e.info.shared
            && !e.info.outgoing
            && matches!(status, FileStatus::Offered | FileStatus::Failed(_))
            && !e.covered()
        {
            FileStatus::Failed(FileError::Disconnected)
        } else {
            status
        };
        e.change(self.now, status, out);
        e.working = false;
        e.pending.clear();
        if !e.info.sharing {
            out.push(Action::FileIo(e.info.id, FileIo::Close));
        }
        if status == FileStatus::Offered {
            e.info.transferred = 0;
        }
        if active && !e.info.outgoing && status != FileStatus::Failed(FileError::Disconnected) {
            let peer = e.info.peer;
            self.start_next_receive(peer, out);
        }
    }

    pub(super) fn end_files(&mut self, peer: PeerId, out: &mut Actions) {
        self.forget_replicas(peer);
        for i in 0..self.files.len() {
            let t = &self.files[i].info;
            if t.shared && !t.outgoing {
                self.source_left(i, peer, out);
            } else if t.peer == peer && !t.status.terminal() {
                self.finish_file(i, FileStatus::Failed(FileError::Disconnected), out);
            }
        }
    }

    pub(super) fn expire_files(&mut self, out: &mut Actions) {
        for i in 0..self.files.len() {
            if self.files[i].download.is_some() {
                self.poll_download(i, out);
                continue;
            }
            let t = &self.files[i].info;
            // 只有同一接收者的正文传输能延长发送端的排队时间。重复的排队通知不续期。
            if t.status == FileStatus::Queued && t.outgoing && self.file_channel_busy(t.peer, true)
            {
                self.files[i].updated = self.now;
            } else if self.files[i].expired(self.now, self.file_progress(t.peer, t.outgoing)) {
                self.control_file(i, Control::Cancel);
                self.finish_file(i, FileStatus::Failed(FileError::Timeout), out);
            }
        }
        self.files
            .retain(|e| e.card().is_some() || !e.info.status.terminal());
        let before = self.files.len();
        self.trim_chat();
        if before != self.files.len() {
            out.push(Action::Changed);
        }
    }

    pub(super) fn close_files(&mut self, out: &mut Actions) {
        for entry in self.files.drain(..) {
            if !entry.info.status.terminal() {
                out.push(Action::FileIo(entry.info.id, FileIo::Close));
            }
        }
        for id in std::mem::take(&mut self.file_sources).into_keys() {
            out.push(Action::FileIo(id, FileIo::Close));
        }
    }
}
