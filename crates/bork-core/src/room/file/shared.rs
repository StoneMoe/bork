//! 一份房间提议可以由多个成员提供。仅在用户确认后才请求清单和文件内容。
use super::*;

// 桌面复用用户文件，64 GiB 正文最多产生 64 MiB 分块索引。移动端须另保留应用内副本。
const MAX_SOURCES: usize = 512;
const MAX_SOURCE_BYTES: u64 = if cfg!(any(target_os = "android", target_os = "ios")) {
    MAX_FILE_BYTES
} else {
    64 * MAX_FILE_BYTES
};

impl Room {
    pub(in crate::room) fn announce_sources(&mut self, peer: PeerId) {
        let partials = self.files.iter().filter_map(Entry::partial_proposal);
        let reliable = &mut self.peers.get_mut(&peer).unwrap().reliable;
        for msg in self
            .file_sources
            .values()
            .map(|s| s.proposal.clone())
            .chain(partials)
        {
            reliable.queue(Channel::FileControl, msg);
            self.next_reliable = Some(self.now);
        }
    }

    pub(super) fn publish(&mut self, msg: Bytes) {
        for peer in self.peers.values_mut().filter(|peer| peer.ready()) {
            peer.reliable.queue(Channel::FileControl, msg.clone());
            self.next_reliable = Some(self.now);
        }
    }

    fn make_source_space(&mut self, size: u64, out: &mut Actions) -> bool {
        let mut bytes = self
            .file_sources
            .values()
            .map(|file| file.size)
            .sum::<u64>()
            + size;
        if bytes <= MAX_SOURCE_BYTES && self.file_sources.len() < MAX_SOURCES {
            return true;
        }
        let active: BTreeSet<_> = self
            .files
            .iter()
            .filter_map(|e| match e.record {
                Record::Upload(id) if !e.info.status.terminal() => Some(id),
                _ => None,
            })
            .collect();
        // 不为放不下的新副本撤掉其他来源，也不打断已经在读的文件。
        let mut idle: Vec<_> = self
            .file_sources
            .iter()
            .filter(|(id, _)| !active.contains(*id))
            .map(|(&id, source)| {
                (
                    source.replicas.is_empty(),
                    source.last_used,
                    id,
                    source.size,
                )
            })
            .collect();
        if bytes > MAX_SOURCE_BYTES + idle.iter().map(|item| item.3).sum::<u64>() {
            return false;
        }
        // 优先回收仍有其他在线来源的副本，同等条件下保留最近被请求的文件。
        idle.sort_unstable();
        for (_, _, id, len) in idle {
            self.withdraw_source(id, out);
            bytes -= len;
            if bytes <= MAX_SOURCE_BYTES {
                return true;
            }
        }
        false
    }

    pub(super) fn provide_file(&mut self, i: usize, out: &mut Actions) -> Result<(), FileError> {
        let replicas = std::mem::take(&mut self.files[i].sources)
            .into_iter()
            .filter_map(|(peer, pieces)| matches!(pieces, Pieces::All).then_some(peer))
            .collect();
        if !self.make_source_space(self.files[i].info.size, out) {
            return Err(FileError::Busy);
        }
        let e = &mut self.files[i];
        e.info.sharing = true;
        let msg = e.proposal(&[]);
        self.file_sources.insert(
            e.info.id,
            SharedFile {
                proposal: msg.clone(),
                size: e.info.size,
                digest: e.info.digest,
                replicas,
                last_used: self.now,
            },
        );
        self.publish(msg);
        Ok(())
    }

    pub(super) fn forget_replicas(&mut self, peer: PeerId) {
        for source in self.file_sources.values_mut() {
            source.replicas.remove(&peer);
        }
    }

    pub(super) fn withdraw_source(&mut self, id: TransferId, out: &mut Actions) {
        if self.file_sources.remove(&id).is_some() {
            if let Some(entry) = self.files.iter_mut().find(|e| e.info.id == id) {
                entry.info.sharing = false;
            }
            self.stop_uploads(id, out);
            out.push(Action::FileIo(id, FileIo::Close));
            out.push(Action::Changed);
        } else if let Some(i) = self.transfer(id) {
            // 临时文件的回读出错，已发布的分块也不能再信任。
            self.finish_file(i, FileStatus::Failed(FileError::Integrity), out);
        }
    }

    pub(super) fn stop_uploads(&mut self, id: TransferId, out: &mut Actions) {
        self.publish(Control::Withdraw.message(id));
        for i in 0..self.files.len() {
            let e = &self.files[i];
            if matches!(e.record, Record::Upload(source) if source == id)
                && !e.info.status.terminal()
            {
                self.finish_file(i, FileStatus::Canceled, out);
            }
        }
    }

    pub(super) fn add_source(&mut self, offer: wire::Offer, out: &mut Actions) {
        let wire::Offer {
            info,
            card,
            root,
            pieces,
        } = offer;
        let peer = info.peer;
        if card.author == self.local {
            return;
        }
        let i = match self.files.iter().position(|e| e.info.id == info.id) {
            Some(i) => {
                let e = &self.files[i];
                if !e.matches_offer(&info, &card, root) {
                    return;
                }
                i
            }
            None => {
                let Ok(i) = self.insert_file(info, card, out) else {
                    return;
                };
                self.files[i].root = root;
                i
            }
        };
        self.files[i].sources.insert(peer, pieces);
        self.sources_changed(i, out);
    }

    pub(super) fn receive_have(
        &mut self,
        peer: PeerId,
        id: TransferId,
        mut msg: Bytes,
        out: &mut Actions,
    ) {
        let Some(i) = self.files.iter().position(|e| e.info.id == id) else {
            return;
        };
        let e = &mut self.files[i];
        let Some(Pieces::Partial(bits)) = e.sources.get_mut(&peer) else {
            return;
        };
        if msg.len() > 2 * HAVE_BATCH || !msg.len().is_multiple_of(2) {
            return;
        }
        let mut changed = false;
        while let Ok(index) = msg.try_get_u16() {
            if usize::from(index) < piece_count(e.info.size) {
                changed |= set_piece(bits, index);
            }
        }
        if changed {
            self.sources_changed(i, out);
        }
    }

    fn sources_changed(&mut self, i: usize, out: &mut Actions) {
        if self.files[i].download.is_some() {
            self.schedule(i, None, out);
            return;
        }
        let e = &mut self.files[i];
        let missing = FileStatus::Failed(FileError::Disconnected);
        if !e.covered() {
            e.change(self.now, missing, out);
        } else if e.info.status == missing {
            e.info.transferred = 0;
            e.change(self.now, FileStatus::Offered, out);
        }
        if let Some(&peer) = e.sources.keys().next() {
            e.info.peer = peer;
        }
    }

    pub(super) fn remove_source(&mut self, peer: PeerId, id: TransferId, out: &mut Actions) {
        if let Some(local) = self.file_sources.get_mut(&id) {
            local.replicas.remove(&peer);
        } else if let Some(i) = self.files.iter().position(|e| e.info.id == id) {
            self.source_left(i, peer, out);
            self.start_next_receive(peer, out);
        }
    }

    pub(super) fn source_left(&mut self, i: usize, peer: PeerId, out: &mut Actions) {
        if self.files[i].sources.remove(&peer).is_none() {
            return;
        }
        self.detach_source(i, peer);
        self.sources_changed(i, out);
    }
}

impl Entry {
    fn matches_offer(&self, info: &Transfer, card: &ChatMessage, root: [u8; 32]) -> bool {
        self.info.shared
            && !self.info.outgoing
            && self.info.status != FileStatus::Completed
            && self.card() == Some(card)
            && self.info.digest == info.digest
            && self.info.name == info.name
            && self.info.size == info.size
            && self.root == root
    }

    pub(super) fn partial_proposal(&self) -> Option<Bytes> {
        let download = self.download.as_ref()?;
        download
            .advertised
            .then(|| self.proposal(&download.verified))
    }
}
