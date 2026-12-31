//! 每份下载只占一个任务。网络可以并行收片，同一临时文件只派发一个写入或提交任务。
use super::*;
use rand_core::Rng;

impl Room {
    pub(super) fn begin_download(&mut self, i: usize, out: &mut Actions) -> Result<(), FileError> {
        let e = &self.files[i];
        if !e.covered() {
            return Err(FileError::Disconnected);
        }
        let peer = e
            .sources
            .keys()
            .copied()
            .find(|&peer| self.link(peer).is_some())
            .ok_or(FileError::Disconnected)?;
        let author = e.card().unwrap().author;
        let others = self
            .peers
            .iter()
            .filter_map(|(&id, peer)| (id != author && peer.path().is_some()).then_some(id));
        let download = Download::new(e.info.size, self.local, others, self.now);
        let e = &mut self.files[i];
        e.info.peer = peer;
        e.info.transferred = 0;
        e.download = Some(download);
        e.change(self.now, FileStatus::Accepting, out);
        e.request(FileIo::Create { share: true }, out);
        Ok(())
    }

    pub(super) fn piece_request(&self, peer: PeerId, id: TransferId) -> Option<(usize, usize)> {
        self.files.iter().enumerate().find_map(|(i, e)| {
            let d = e.download.as_ref()?;
            let slot = d
                .requests
                .iter()
                .position(|r| r.peer == peer && r.wire == Some(id))?;
            Some((i, slot))
        })
    }

    pub(super) fn receive_piece(&mut self, i: usize, slot: usize, msg: Bytes, out: &mut Actions) {
        let e = &mut self.files[i];
        let d = e.download.as_mut().unwrap();
        let r = &mut d.requests[slot];
        if r.index == MANIFEST {
            if d.accept_manifest(e.info.size, e.root, msg) {
                let reuse = d.requests.swap_remove(slot);
                self.schedule(i, Some(reuse), out);
            } else {
                self.reject_request(i, slot, FileError::Integrity, out);
            }
            return;
        }
        if !r.receive(e.info.size, msg, self.now) {
            return;
        }
        if r.pending() {
            // 房间文件按收齐的块释放发送窗口。最后一块要等整片校验落盘再续取。
            let ack = Control::Ack.message(r.wire.unwrap());
            let peer = r.peer;
            if !self.queue_file(peer, Channel::FileControl, ack) {
                self.reject_request(i, slot, FileError::Busy, out);
            }
        } else {
            self.write_ready(i, out);
        }
    }

    fn write_ready(&mut self, i: usize, out: &mut Actions) {
        let e = &mut self.files[i];
        if !e.working
            && let Some(job) = e.download.as_mut().and_then(|d| d.ready_write())
        {
            e.request(job, out);
        }
    }

    pub(super) fn piece_written(&mut self, i: usize, out: &mut Actions) {
        let e = &mut self.files[i];
        let d = e.download.as_mut().unwrap();
        let r = d.take_writer().expect("写入结果对应唯一的待写分片");
        set_piece(&mut d.verified, r.index);
        e.info.transferred += (e.info.size - piece_offset(r.index)).min(PIECE as u64);
        if e.info.transferred < e.info.size {
            d.pending.push(r.index);
            self.announce_progress(i, false);
        }
        self.schedule(i, Some(r), out);
    }

    fn announce_progress(&mut self, i: usize, flush: bool) {
        let e = &mut self.files[i];
        let d = e.download.as_mut().unwrap();
        if d.pending.is_empty() {
            return;
        }
        // 第一片立即可见。连续写入时合并增量，慢速链路由房间时钟补发余下的片号。
        let msg = if !d.advertised {
            d.advertised = true;
            d.pending.clear();
            d.announced = self.now;
            e.partial_proposal().unwrap()
        } else {
            if !flush
                && d.pending.len() < HAVE_BATCH
                && self.now - d.announced < Duration::from_millis(250)
            {
                return;
            }
            let msg = wire::have(e.info.id, &d.pending);
            d.pending.clear();
            d.announced = self.now;
            msg
        };
        self.publish(msg);
    }

    pub(super) fn bad_piece(&mut self, i: usize, out: &mut Actions) -> bool {
        let Some(r) = self.files[i]
            .download
            .as_mut()
            .and_then(|d| d.take_writer())
        else {
            return false;
        };
        self.drop_request(i, r, FileError::Integrity, out);
        true
    }

    pub(super) fn reject_request(
        &mut self,
        i: usize,
        slot: usize,
        problem: FileError,
        out: &mut Actions,
    ) {
        let d = self.files[i].download.as_mut().unwrap();
        if !d.requests[slot].pending() {
            // 对方在整片收齐后停止上传。保留待写入的片，放行等待同一来源的文件。
            let peer = d.requests[slot].peer;
            self.detach_source(i, peer, out);
            return;
        }
        let r = d.requests.swap_remove(slot);
        self.drop_request(i, r, problem, out);
    }

    fn drop_request(&mut self, i: usize, r: Request, problem: FileError, out: &mut Actions) {
        self.files[i]
            .download
            .as_mut()
            .unwrap()
            .excluded
            .insert(r.peer, problem);
        self.release_request(r, Control::Cancel, out);
        self.schedule(i, None, out);
    }

    // 选片、登记占用和发出请求都在房间线程执行。写入完成前也不把该片分给其他来源。
    pub(super) fn schedule(&mut self, i: usize, reuse: Option<Request>, out: &mut Actions) {
        let e = &self.files[i];
        let Some(d) = &e.download else { return };
        // 创建和最终提交期间收到来源公告，只更新记录，不再派发读写。
        if e.working
            && (e.info.status == FileStatus::Accepting || e.info.transferred == e.info.size)
        {
            return;
        }
        if d.manifest.is_some() && e.info.transferred == e.info.size {
            if let Some(r) = reuse {
                self.release_request(r, Control::Ack, out)
            }
            let e = &mut self.files[i];
            e.change(self.now, FileStatus::Transferring, out);
            e.request(FileIo::Finalize(e.info.digest), out);
            return;
        }
        self.write_ready(i, out);
        if let Some(r) = reuse
            && let Some(id) = r.wire
            && !self.assign_piece(i, r.peer, Some(id))
        {
            self.release_request(r, Control::Ack, out);
        }
        self.fill_requests(i);
        self.download_status(i, out);
    }

    fn fill_requests(&mut self, i: usize) {
        let e = &self.files[i];
        let d = e.download.as_ref().unwrap();
        if !d.can_assign(&e.info) {
            return;
        }
        let author = e.card().unwrap().author;
        let mut peers: Vec<_> = e
            .sources
            .keys()
            .copied()
            .filter_map(|id| {
                let link = self.link(id)?;
                if d.excluded.contains_key(&id) || self.file_channel_busy(id, false) {
                    return None;
                }
                let rank = self.local.as_bytes()[0] ^ id.as_bytes()[0];
                Some((!link.path().direct(), id == author, link.rtt()?, rank, id))
            })
            .collect();
        peers.sort_unstable();
        for (_, _, _, _, peer) in peers {
            if self.assign_piece(i, peer, None) {
                let e = &self.files[i];
                if !e.download.as_ref().unwrap().can_assign(&e.info) {
                    break;
                }
            }
        }
    }

    fn assign_piece(&mut self, i: usize, peer: PeerId, reuse: Option<TransferId>) -> bool {
        let e = &self.files[i];
        let Some(index) = e.pick_piece(peer) else {
            return false;
        };
        let wire = reuse.unwrap_or_else(|| {
            let mut raw = [0; 16];
            self.rng.fill_bytes(&mut raw);
            TransferId(raw)
        });
        let msg = wire::request(wire, &e.info, index);
        if !self.request_file_data(peer, wire, msg) {
            return false;
        }
        let complete = matches!(self.files[i].sources.get(&peer), Some(Pieces::All));
        let d = self.files[i].download.as_mut().unwrap();
        // 接力片和临时跳过的片都不改变本机的选片顺序，避免各下载者的起点再次重合。
        if index != MANIFEST && complete {
            d.cursor = d.cursor.wrapping_add(1);
        }
        d.requests.push(Request::new(peer, wire, index, self.now));
        true
    }

    fn download_status(&mut self, i: usize, out: &mut Actions) {
        let e = &mut self.files[i];
        let d = e.download.as_ref().unwrap();
        if let Some(r) = d.requests.first() {
            e.info.peer = r.peer;
            e.change(self.now, FileStatus::Transferring, out);
        } else if e
            .sources
            .keys()
            .any(|id| !d.excluded.contains_key(id) && e.pick_piece(*id).is_some())
        {
            if e.info.status != FileStatus::Queued {
                e.change(self.now, FileStatus::Queued, out);
            }
        } else if let Some(error) = d.excluded.values().copied().next() {
            self.finish_file(i, FileStatus::Failed(error), out);
        } else if e.info.status != FileStatus::WaitingForSource {
            // 不含缺失片的公告不能延长临时文件的保留时间。
            e.change(self.now, FileStatus::WaitingForSource, out);
        }
    }

    fn release_request(&mut self, r: Request, control: Control, out: &mut Actions) {
        if let Some(id) = r.wire {
            self.end_request(r.peer, id, control);
            self.start_next_receive(r.peer, out);
        }
    }

    fn end_request(&mut self, peer: PeerId, id: TransferId, control: Control) {
        self.queue_file(peer, Channel::FileControl, control.message(id));
        if let Some(p) = self.peers.get_mut(&peer) {
            p.reliable.discard_file(false);
        }
    }

    pub(super) fn detach_source(&mut self, i: usize, peer: PeerId, out: &mut Actions) {
        let Some(d) = &mut self.files[i].download else {
            return;
        };
        d.excluded.remove(&peer);
        let Some(slot) = d
            .requests
            .iter()
            .position(|r| r.peer == peer && r.wire.is_some())
        else {
            return;
        };
        if d.requests[slot].pending() {
            d.requests.swap_remove(slot);
        } else {
            d.requests[slot].wire = None;
        }
        if let Some(p) = self.peers.get_mut(&peer) {
            p.reliable.discard_file(false);
        }
        self.start_next_receive(peer, out);
    }

    pub(super) fn close_download(&mut self, i: usize, out: &mut Actions) {
        let e = &mut self.files[i];
        let d = e.download.take().unwrap();
        if d.advertised && !e.info.sharing {
            let id = e.info.id;
            self.stop_uploads(id, out);
        }
        // 所有旧请求都排入取消消息后再调度，避免下一个任务提前占用尚未关闭的上传。
        for r in &d.requests {
            if let Some(id) = r.wire {
                self.end_request(r.peer, id, Control::Cancel);
            }
        }
        for r in d.requests {
            if r.wire.is_some() {
                self.start_next_receive(r.peer, out);
            }
        }
    }

    pub(super) fn poll_download(&mut self, i: usize, out: &mut Actions) {
        self.announce_progress(i, true);
        let e = &self.files[i];
        let d = e.download.as_ref().unwrap();
        let stalled = d.requests.iter().position(|r| {
            // 同一来源同一方向只有一个在途文件请求。
            r.stalled(self.now, e.info.size, self.file_progress(r.peer, false))
        });
        if let Some(slot) = stalled {
            self.reject_request(i, slot, FileError::Timeout, out);
        } else if e.info.status == FileStatus::WaitingForSource {
            if self.now - e.updated >= Duration::from_secs(120) {
                self.finish_file(i, FileStatus::Failed(FileError::Timeout), out);
            }
        } else if e.info.status == FileStatus::Queued {
            self.schedule(i, None, out);
        }
    }
}
