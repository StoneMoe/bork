//! 传输协议只持有进度、摘要和会话关系。文件路径和打开的句柄留给宿主。
use super::*;
use bytes::{Buf, BufMut};

pub const BLOCK: usize = 32 * 1024;
pub const MAX_FILE_BYTES: u64 = 1 << 30;
const MAX_RECORDS: usize = 32;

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
    Transferring,
    Waiting,
    Completed,
    Rejected,
    Canceled,
    Failed(FileError),
}

impl FileStatus {
    fn uses_data_channel(self) -> bool {
        matches!(self, Self::Accepting | Self::Transferring | Self::Waiting)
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
    pub name: String,
    pub status: FileStatus,
    pub size: u64,
    pub transferred: u64,
    pub digest: [u8; 32],
}

pub enum FileCommand {
    Offer {
        id: TransferId,
        peer: PeerId,
        name: String,
    },
    Accept(TransferId),
    Reject(TransferId),
    Cancel(TransferId),
    Dismiss(TransferId), // 只移除本机已结束的记录，不撤销传输或删除文件。
}

#[derive(Debug)]
pub enum FileIo {
    Hash,
    Create,
    Read(usize),
    Write(Bytes),
    Finalize([u8; 32]),
    Close,
}

pub enum FileResult {
    Hashed { size: u64, digest: [u8; 32] },
    Created,
    Read(Bytes),
    Written,
    Saved,
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum Control {
    Offer = 1,
    Accept = 2,
    Reject = 3,
    Cancel = 4,
    Ack = 5,
    Queued = 6, // 只通知排队状态。旧客户端忽略此消息，双方仍用 Accept 启动正文传输。
}

fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && name.len() <= 255 && !name.contains(['\0', '/', '\\'])
}

impl Transfer {
    fn remaining(&self) -> usize {
        (self.size - self.transferred).min(BLOCK as u64) as usize
    }

    fn control(&self, kind: Control) -> Bytes {
        let mut msg = Vec::with_capacity(17);
        msg.put_u8(kind as u8);
        msg.extend_from_slice(&self.id.0);
        if matches!(kind, Control::Offer) {
            msg.put_u64(self.size);
            msg.extend_from_slice(&self.digest);
            msg.extend_from_slice(self.name.as_bytes());
        }
        msg.into()
    }

    fn offered(peer: PeerId, id: TransferId, mut body: Bytes) -> Option<Self> {
        if body.len() < 41 {
            return None;
        }
        let size = body.get_u64();
        let mut digest = [0; 32];
        body.copy_to_slice(&mut digest);
        let name = str::from_utf8(&body).ok()?;
        if size > MAX_FILE_BYTES || !valid_name(name) {
            return None;
        }
        Some(Self {
            id,
            peer,
            name: name.into(),
            outgoing: false,
            status: FileStatus::Offered,
            size,
            digest,
            transferred: 0,
        })
    }
}

pub(super) struct Entry {
    info: Transfer,
    working: bool,
    updated: Instant,
}

impl Entry {
    fn change(&mut self, now: Instant, status: FileStatus, out: &mut Actions) {
        self.updated = now;
        self.info.status = status;
        out.push(Action::Changed);
    }

    fn request(&mut self, job: FileIo, out: &mut Actions) {
        self.working = true;
        out.push(Action::FileIo(self.info.id, job));
    }

    fn expired(&self, now: Instant) -> bool {
        let timeout = match self.info.status {
            FileStatus::Queued if !self.info.outgoing => return false,
            FileStatus::Offered => 600,
            _ => 120,
        };
        !self.working
            && !self.info.status.terminal()
            && now - self.updated >= Duration::from_secs(timeout)
    }
}

impl Room {
    pub fn transfers(&self) -> impl Iterator<Item = &Transfer> {
        self.files.iter().map(|e| &e.info)
    }

    fn transfer(&self, id: TransferId) -> Option<usize> {
        self.files
            .iter()
            .position(|e| e.info.id == id && !e.info.status.terminal())
    }

    fn insert_file(&mut self, info: Transfer, out: &mut Actions) -> Result<usize, FileError> {
        if info.id.0 == [0; 16] || self.transfers().any(|t| t.id == info.id) {
            return Err(FileError::Busy);
        }
        if self.files.len() >= MAX_RECORDS {
            let Some(n) = self.files.iter().position(|e| e.info.status.terminal()) else {
                // 满额时结束对端的新提议，避免发送者一直等到超时。接收者没有主动拒绝。
                if !info.outgoing {
                    let cancel = info.control(Control::Cancel);
                    self.queue_file(info.peer, Channel::FileControl, cancel);
                }
                return Err(FileError::Busy);
            };
            self.files.remove(n);
        }
        self.files.push(Entry {
            info,
            working: false,
            updated: self.now,
        });
        out.push(Action::Changed);
        Ok(self.files.len() - 1)
    }

    pub fn file_command(
        &mut self,
        now: Instant,
        command: FileCommand,
        out: &mut Vec<Action>,
    ) -> Result<(), FileError> {
        self.now = now;
        match command {
            FileCommand::Offer { id, peer, name } => self.offer_file(id, peer, name, out),
            FileCommand::Accept(id) => self.answer(id, true, out),
            FileCommand::Reject(id) => self.answer(id, false, out),
            FileCommand::Dismiss(id) => {
                // 快照生成后记录可能已被新传输淘汰。
                if let Some(i) = self
                    .files
                    .iter()
                    .position(|e| e.info.id == id && e.info.status.terminal())
                {
                    self.files.remove(i);
                    out.push(Action::Changed);
                }
                Ok(())
            }
            FileCommand::Cancel(id) => {
                let index = self.transfer(id).ok_or(FileError::Missing)?;
                self.control_file(index, Control::Cancel);
                self.finish_file(index, FileStatus::Canceled, out);
                Ok(())
            }
        }
    }

    fn offer_file(
        &mut self,
        id: TransferId,
        peer: PeerId,
        name: String,
        out: &mut Actions,
    ) -> Result<(), FileError> {
        if self.peers.get(&peer).and_then(Peer::path).is_none() {
            return Err(FileError::Disconnected);
        }
        if !valid_name(&name) {
            return Err(FileError::InvalidName);
        }
        let info = Transfer {
            id,
            peer,
            outgoing: true,
            name,
            status: FileStatus::Preparing,
            size: 0,
            transferred: 0,
            digest: [0; 32],
        };
        let i = self.insert_file(info, out)?;
        self.files[i].request(FileIo::Hash, out);
        Ok(())
    }

    fn answer(&mut self, id: TransferId, accept: bool, out: &mut Actions) -> Result<(), FileError> {
        let i = self.transfer(id).ok_or(FileError::Missing)?;
        let info = &self.files[i].info;
        if info.outgoing || info.status != FileStatus::Offered {
            return Err(FileError::Missing);
        }
        if !accept {
            self.control_file(i, Control::Reject);
            self.finish_file(i, FileStatus::Rejected, out);
            return Ok(());
        }
        if self.file_channel_busy(info) {
            self.notify_file(i, Control::Queued)?;
            self.files[i].change(self.now, FileStatus::Queued, out);
        } else {
            self.start_receiving(i, out);
        }
        Ok(())
    }

    fn file_channel_busy(&self, info: &Transfer) -> bool {
        self.transfers().any(|t| {
            t.peer == info.peer && t.outgoing == info.outgoing && t.status.uses_data_channel()
        })
    }

    fn start_receiving(&mut self, i: usize, out: &mut Actions) {
        self.files[i].change(self.now, FileStatus::Accepting, out);
        self.files[i].request(FileIo::Create, out);
    }

    fn start_next_receive(&mut self, peer: PeerId, out: &mut Actions) {
        // 接收端的排队时间只在用户确认时写入，按确认顺序接收。
        let next = self
            .files
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                e.info.peer == peer && !e.info.outgoing && e.info.status == FileStatus::Queued
            })
            .min_by_key(|(_, e)| e.updated);
        if let Some((i, _)) = next {
            self.start_receiving(i, out);
        }
    }

    fn queue_file(&mut self, id: PeerId, channel: Channel, data: Bytes) -> bool {
        let Some(peer) = self.peers.get_mut(&id).filter(|p| p.path().is_some()) else {
            return false;
        };
        self.next_reliable = Some(self.now);
        peer.reliable.queue(channel, data)
    }

    fn control_file(&mut self, i: usize, kind: Control) -> bool {
        let info = &self.files[i].info;
        self.queue_file(info.peer, Channel::FileControl, info.control(kind))
    }

    pub(super) fn receive_file(
        &mut self,
        peer: PeerId,
        channel: Channel,
        mut msg: Bytes,
        out: &mut Actions,
    ) {
        if msg.len() < 17 {
            return;
        }
        let kind = if channel == Channel::FileData {
            0
        } else {
            msg.get_u8()
        };
        let mut raw = [0; 16];
        msg.copy_to_slice(&mut raw);
        let id = TransferId(raw);
        if kind == Control::Offer as u8 {
            if let Some(offer) = Transfer::offered(peer, id, msg) {
                let _ = self.insert_file(offer, out);
            }
            return;
        }
        let Some(i) = self
            .transfer(id)
            .filter(|&i| self.files[i].info.peer == peer)
        else {
            return;
        };
        if channel == Channel::FileData {
            return self.receive_block(i, msg, out);
        }
        if msg.is_empty() {
            self.receive_control(i, kind, out);
        }
    }

    fn receive_control(&mut self, i: usize, kind: u8, out: &mut Actions) {
        let t = &self.files[i].info;
        use FileStatus::*;
        match (kind, t.outgoing, t.status) {
            (2, true, Offered | Queued) => self.start_sending(i, out),
            (3, true, Offered) => self.finish_file(i, Rejected, out),
            (4, _, _) => self.finish_file(i, Canceled, out),
            (5, true, Waiting) => self.ack_block(i, out),
            (6, true, Offered) => self.files[i].change(self.now, Queued, out),
            _ => {}
        }
    }

    fn start_sending(&mut self, i: usize, out: &mut Actions) {
        let info = &self.files[i].info;
        if self.file_channel_busy(info) {
            self.control_file(i, Control::Cancel);
            self.finish_file(i, FileStatus::Failed(FileError::Busy), out);
        } else if info.size == 0 {
            self.files[i].change(self.now, FileStatus::Waiting, out);
        } else {
            self.read_block(i, out);
        }
    }

    fn receive_block(&mut self, i: usize, msg: Bytes, out: &mut Actions) {
        let e = &mut self.files[i];
        if e.info.outgoing || e.info.status != FileStatus::Transferring || e.working {
            return;
        }
        if msg.len() == e.info.remaining() {
            e.request(FileIo::Write(msg), out);
        }
    }

    fn read_block(&mut self, i: usize, out: &mut Actions) {
        let e = &mut self.files[i];
        e.change(self.now, FileStatus::Transferring, out);
        e.request(FileIo::Read(e.info.remaining()), out);
    }

    fn ack_block(&mut self, i: usize, out: &mut Actions) {
        let t = &mut self.files[i].info;
        self.peers
            .get_mut(&t.peer)
            .unwrap()
            .reliable
            .discard_file(true);
        self.next_reliable = Some(self.now);
        t.transferred += t.remaining() as u64;
        if t.transferred == t.size {
            self.finish_file(i, FileStatus::Completed, out);
        } else {
            self.read_block(i, out);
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
        if let Err(problem) = result.and_then(|reply| self.advance_file(i, reply, out)) {
            self.control_file(i, Control::Cancel);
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
            Hashed { size, digest } => {
                if size > MAX_FILE_BYTES {
                    return Err(FileError::TooLarge);
                }
                self.files[i].info.size = size;
                self.files[i].info.digest = digest;
                self.notify_file(i, Control::Offer)?;
                self.files[i].change(self.now, FileStatus::Offered, out);
            }
            Created => {
                self.notify_file(i, Control::Accept)?;
                self.after_write(i, out);
            }
            Read(data) => self.send_block(i, data, out)?,
            Written => {
                let t = &mut self.files[i].info;
                t.transferred += t.remaining() as u64;
                if t.transferred < t.size {
                    self.notify_file(i, Control::Ack)?;
                }
                self.after_write(i, out);
            }
            Saved => {
                self.notify_file(i, Control::Ack)?;
                self.finish_file(i, FileStatus::Completed, out);
            }
        }
        Ok(())
    }

    fn notify_file(&mut self, i: usize, kind: Control) -> Result<(), FileError> {
        self.control_file(i, kind)
            .then_some(())
            .ok_or(FileError::Busy)
    }

    fn send_block(&mut self, i: usize, data: Bytes, out: &mut Actions) -> Result<(), FileError> {
        let t = &self.files[i].info;
        if data.len() != t.remaining() {
            return Err(FileError::Io);
        }
        let mut msg = Vec::with_capacity(16 + data.len());
        msg.extend_from_slice(&t.id.0);
        msg.extend_from_slice(&data);
        if !self.queue_file(t.peer, Channel::FileData, msg.into()) {
            return Err(FileError::Busy);
        }
        self.files[i].change(self.now, FileStatus::Waiting, out);
        Ok(())
    }

    fn after_write(&mut self, i: usize, out: &mut Actions) {
        let e = &mut self.files[i];
        e.change(self.now, FileStatus::Transferring, out);
        if e.info.transferred == e.info.size {
            e.request(FileIo::Finalize(e.info.digest), out);
        }
    }

    fn finish_file(&mut self, i: usize, status: FileStatus, out: &mut Actions) {
        let e = &mut self.files[i];
        let active = e.info.status.uses_data_channel();
        if active && let Some(peer) = self.peers.get_mut(&e.info.peer) {
            peer.reliable.discard_file(e.info.outgoing);
            self.next_reliable = Some(self.now);
        }
        e.change(self.now, status, out);
        e.working = false;
        out.push(Action::FileIo(e.info.id, FileIo::Close));
        if active && !e.info.outgoing && status != FileStatus::Failed(FileError::Disconnected) {
            let peer = e.info.peer;
            self.start_next_receive(peer, out);
        }
    }

    pub(super) fn end_files(&mut self, peer: PeerId, out: &mut Actions) {
        for i in 0..self.files.len() {
            let t = &self.files[i].info;
            if t.peer == peer && !t.status.terminal() {
                self.finish_file(i, FileStatus::Failed(FileError::Disconnected), out);
            }
        }
    }

    pub(super) fn expire_files(&mut self, out: &mut Actions) {
        for i in 0..self.files.len() {
            let t = &self.files[i].info;
            // 只有同一接收者的正文传输能延长发送端的排队时间。重复的排队通知不续期。
            if t.status == FileStatus::Queued && t.outgoing && self.file_channel_busy(t) {
                self.files[i].updated = self.now;
            } else if self.files[i].expired(self.now) {
                self.control_file(i, Control::Cancel);
                self.finish_file(i, FileStatus::Failed(FileError::Timeout), out);
            }
        }
    }
}
