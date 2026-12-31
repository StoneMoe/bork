//! 同一接收者每次只取一片。复用读句柄，直到对方结束请求或来源撤下。
use super::*;

impl Room {
    pub(super) fn serve_shared(
        &mut self,
        peer: PeerId,
        id: TransferId,
        msg: Bytes,
        out: &mut Actions,
    ) {
        let Some((source, index, digest)) = wire::read_request(msg) else {
            return;
        };
        // 清单只能作为一次新请求的起点，避免复用部分文件的读句柄重新读清单。
        if index == MANIFEST && self.file_id_used(id) {
            return;
        }
        let Some((size, manifest)) = self.offered_piece(source, index, digest) else {
            self.queue_file(
                peer,
                Channel::FileControl,
                Control::Withdraw.message(source),
            );
            return;
        };
        let Some(i) = self.upload_slot(peer, id, source, digest) else {
            self.queue_file(peer, Channel::FileControl, Control::Cancel.message(id));
            return;
        };
        let e = &mut self.files[i];
        e.change(self.now, FileStatus::Transferring, out);
        if index == MANIFEST {
            if let Some(bytes) = manifest {
                if let Err(error) = self.send_manifest(i, bytes) {
                    self.control_file(i, Control::Cancel);
                    self.finish_file(i, FileStatus::Failed(error), out);
                }
            } else {
                e.request(FileIo::ReadManifest { source }, out);
            }
            return;
        }
        let offset = piece_offset(index);
        e.info.transferred = offset;
        e.info.size = size.min(offset + PIECE as u64);
        e.sent = offset;
        e.read_next(self.bulk_budget.rate, out);
    }

    fn offered_piece(
        &mut self,
        id: TransferId,
        index: u16,
        digest: [u8; 32],
    ) -> Option<(u64, Option<Bytes>)> {
        if let Some(source) = self.file_sources.get_mut(&id) {
            if source.digest != digest || (index != MANIFEST && piece_offset(index) >= source.size)
            {
                return None;
            }
            source.last_used = self.now;
            return Some((source.size, None));
        }
        let e = self
            .files
            .iter()
            .find(|e| e.info.id == id && e.info.digest == digest)?;
        let d = e.download.as_ref()?;
        if !d.advertised || (index != MANIFEST && !contains(&d.verified, index)) {
            return None;
        }
        Some((e.info.size, d.manifest.clone()))
    }

    fn upload_slot(
        &mut self,
        peer: PeerId,
        id: TransferId,
        source: TransferId,
        digest: [u8; 32],
    ) -> Option<usize> {
        if let Some(i) = self.wire_transfer(peer, id) {
            let e = &self.files[i];
            // 同一有序通道上，新请求隐含确认上一片的最后一块。
            return (matches!(e.record, Record::Upload(old) if old == source)
                && !e.working
                && e.sent == e.info.size)
                .then_some(i);
        }
        if self.file_id_used(id) || self.file_channel_busy(peer, true) {
            return None;
        }
        let info = Transfer {
            id,
            peer,
            outgoing: true,
            shared: true,
            sharing: false,
            transferred: 0,
            status: FileStatus::Offered,
            name: String::new(),
            digest,
            size: 0,
        };
        self.files
            .push(Entry::new(self.now, info, Record::Upload(source)));
        Some(self.files.len() - 1)
    }

    pub(super) fn send_manifest(&mut self, i: usize, data: Bytes) -> Result<(), FileError> {
        let t = &self.files[i].info;
        let mut msg = Vec::with_capacity(16 + data.len());
        msg.extend_from_slice(&t.id.0);
        msg.extend_from_slice(&data);
        // 大文件清单最多 128 KiB。它和正文使用同一个低优先级窗口。
        self.queue_file(t.peer, Channel::FileData, msg.into())
            .then_some(())
            .ok_or(FileError::Busy)
    }
}
