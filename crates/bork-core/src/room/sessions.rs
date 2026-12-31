use super::*;
use link::{FAILOVER, Outcome, TIMEOUT};
use protocol::{LEAVE, PING, PONG, SessionHello};

impl Room {
    pub(super) fn packet(&mut self, path: Path, data: &[u8], out: &mut Actions) {
        match protocol::packet_kind(data) {
            Some(protocol::PROBE) => {
                if let Some(id) = self.keys.parse_probe(data).filter(|id| id != &self.local) {
                    self.greet(id, path, out);
                }
            }
            Some(protocol::HELLO) => {
                if let Some(hello) = self
                    .keys
                    .parse_hello(data)
                    .filter(|h| h.peer_id() != self.local)
                {
                    self.accept_hello(hello, path);
                }
            }
            Some(PING | PONG | LEAVE) => self.control(path, data, out),
            Some(protocol::VOICE | protocol::SCREEN_AUDIO | protocol::VIDEO) => {
                if let Path::Direct(from) = path {
                    self.receive_media(from, data, out);
                }
            }
            Some(kind @ (protocol::RELIABLE | protocol::BRIDGE | protocol::BRIDGE_LOW)) => {
                self.session_data(kind, path, data, out);
            }
            _ => {}
        }
    }

    fn greet(&mut self, id: PeerId, path: Path, out: &mut Actions) {
        if let Some(peer) = self.peers.get_mut(&id)
            && let Some(link) = peer.pending.as_mut().or(peer.active.as_mut())
        {
            link.announce(path, self.now, &mut self.outbound);
            link.ping(self.now, &mut self.outbound);
        } else if self.local < id {
            self.initiate(id, path);
        } else {
            self.probe(path, out);
        }
    }

    fn initiate(&mut self, id: PeerId, path: Path) {
        let Some(start) = self.keys.initiate(self.local, id, &mut self.rng) else {
            return;
        };
        let mut link = Link::initiating(start, path, self.now);
        link.announce(path, self.now, &mut self.outbound);
        self.peers.entry(id).or_default().pending = Some(link);
    }

    fn accept_hello(&mut self, remote: SessionHello, path: Path) {
        let id = remote.peer_id();
        if let Some(peer) = self.peers.get_mut(&id) {
            if let Some(link) = peer.active.as_mut().filter(|link| link.matches(&remote)) {
                link.add_path(path, self.now);
                link.ping(self.now, &mut self.outbound);
                return;
            }
            if peer
                .pending
                .as_ref()
                .is_some_and(|link| link.matches(&remote))
            {
                // 先按身份、SessionID 匹配，再消耗一次性私钥。
                peer.pending = peer
                    .pending
                    .take()
                    .and_then(|link| link.complete(remote, path, self.now));
                if let Some(link) = &mut peer.pending {
                    link.add_path(path, self.now);
                    link.ping(self.now, &mut self.outbound);
                }
                return;
            }
        }
        self.new_hello(remote, path);
    }

    fn new_hello(&mut self, remote: SessionHello, path: Path) {
        let id = remote.peer_id();
        if self.local < id {
            let current = self
                .peers
                .get_mut(&id)
                .and_then(|p| p.pending.as_mut().or(p.active.as_mut()));
            if let Some(link) = current.filter(|l| l.hello().session_id() != remote.session_id()) {
                link.announce(path, self.now, &mut self.outbound);
            } else {
                self.initiate(id, path);
            }
            return;
        }
        let Some(session) = self.keys.respond(self.local, remote, &mut self.rng) else {
            return;
        };
        let mut link = Link::responding(session, path, self.now);
        link.announce(path, self.now, &mut self.outbound);
        link.ping(self.now, &mut self.outbound);
        self.peers.entry(id).or_default().pending = Some(link);
    }

    pub(super) fn find_session(&self, data: &[u8], path: Option<Path>) -> Option<(PeerId, bool)> {
        let session_id = data.get(5..21)?;
        let matches = |link: &Link| {
            link.hello().session_id() == session_id && path.is_none_or(|p| link.accepts(p))
        };
        self.peers.iter().find_map(|(&id, peer)| {
            if peer.active.as_ref().is_some_and(matches) {
                return Some((id, false));
            }
            peer.pending
                .as_ref()
                .is_some_and(matches)
                .then_some((id, true))
        })
    }

    fn control(&mut self, path: Path, data: &[u8], out: &mut Actions) {
        // 对端 NAT 可能换了端口。仅允许已建立会话的直连 Ping 从新源发起验证。
        let ping = matches!(path, Path::Direct(addr) if data[4] == PING
            && valid_address(addr) && !self.local_addresses.contains(&addr));
        let Some((id, pending)) = self.find_session(data, (!ping).then_some(path)) else {
            return;
        };
        let peer = self.peers.get_mut(&id).unwrap();
        let before = peer.path();
        let feedback = (!pending && path.direct() && peer.ready())
            .then_some(|| self.streams.voice_loss(id, self.now));
        let link = if pending {
            &mut peer.pending
        } else {
            &mut peer.active
        };
        let Some(link) = link else {
            return;
        };
        if pending && !link.accepts(path) {
            return;
        }
        let result = link.control(path, data, self.now, feedback, &mut self.outbound);
        if result.is_some() && !pending {
            self.streams.observe_screen_path(id, link, self.now);
        }
        match result {
            // 响应方的首个 Ping 可能比 Session Hello 先到，发起方当时还无法验证。
            // 收到已认证的 Ping 后，才知道发起方已能回复。
            Some(Outcome::Ignore) if pending && ping && id < self.local => {
                link.retry_first_ping(path, self.now, &mut self.outbound);
            }
            Some(Outcome::Leave) if !pending => self.forget(id, out),
            Some(Outcome::Confirmed) => self.confirmed(id, pending, before, out),
            _ => {}
        }
    }

    fn start_session(&mut self, id: PeerId, out: &mut Actions) {
        let peer = self.peers.get_mut(&id).unwrap();
        let replaced = peer.active.is_some();
        // 版本、可靠队列和转发分配只属于原会话。新路径认证成功后一起替换。
        *peer = Peer {
            active: peer.pending.take(),
            ..Peer::default()
        };
        peer.reliable
            .queue(Channel::Member, ClientInfo::announcement(&self.state));
        self.next_reliable = Some(self.now);
        if replaced {
            self.end_files(id, out);
            self.disconnected(id, out);
        }
    }

    fn confirmed(&mut self, id: PeerId, pending: bool, before: Option<Path>, out: &mut Actions) {
        if pending {
            return self.start_session(id, out);
        }
        let peer = self.peers.get_mut(&id).unwrap();
        if before.is_none() && peer.reliable.busy() {
            // 首次交换期间也可能失联。恢复后让原队列继续发送。
            self.next_reliable = Some(self.now);
        }
        let Some(path) = peer.path() else { return };
        if before.is_none() {
            peer.reliable
                .queue(Channel::Screen, self.streams.state_for(id));
            self.next_reliable = Some(self.now);
            self.fetch_chat();
        }
        if before.is_some_and(Path::direct) && !path.direct() {
            // 换路可能早于下一轮失联检查。桥接路径不能再作为另一条桥的第一跳。
            self.disconnect_dependents(id, out);
        }
        if before != Some(path) {
            self.changed(out);
        } else {
            out.push(Action::Changed);
        }
        if self.fanout.contains_key(&id)
            && let Some(feedback) = self.voice_feedback()
        {
            out.push(Action::VoiceFeedback(feedback));
        }
    }

    pub(super) fn expire(&mut self, out: &mut Actions) {
        let mut lost = vec![];
        let mut expired = vec![];
        for (&id, peer) in &mut self.peers {
            if peer.expires.is_some_and(|expiry| expiry <= self.now) {
                peer.neighbors.clear();
                peer.expires = None;
                self.fanout_dirty = true;
            }
            if peer
                .pending
                .as_ref()
                .is_some_and(|link| self.now - link.last_rx >= TIMEOUT)
            {
                peer.pending = None;
            }
            let Some(link) = &mut peer.active else {
                continue;
            };
            let age = self.now - link.last_rx;
            if age >= FAILOVER && link.disconnect() {
                lost.push((id, link.path()));
            }
            if age >= TIMEOUT {
                peer.active = None;
                expired.push(id);
                out.push(Action::Changed);
            }
        }
        self.peers
            .retain(|_, p| p.active.is_some() || p.pending.is_some());
        // 单向丢包时另一端未必察觉路径中断。保留同一会话的文件和可靠队列，
        // 路径恢复即可继续。只有会话过期、替换或成员离房才释放传输。
        for id in expired {
            self.end_files(id, out);
        }
        for (id, path) in lost {
            if let Path::Direct(addr) = path {
                self.remember_path(addr);
            }
            self.disconnected(id, out);
        }
    }

    fn forget(&mut self, id: PeerId, out: &mut Actions) {
        self.peers.remove(&id);
        self.end_files(id, out);
        for peer in self.peers.values_mut() {
            peer.neighbors.remove(&id);
            peer.forward_to.retain(|target| target != &id);
            peer.viewing.forward.retain(|target| target != &id);
        }
        self.disconnected(id, out);
    }

    fn disconnected(&mut self, id: PeerId, out: &mut Actions) {
        self.streams.video.forget(id);
        out.push(Action::Forget(id));
        self.disconnect_dependents(id, out);
        self.chat_disconnected(id);
        self.changed(out);
    }

    fn disconnect_dependents(&mut self, id: PeerId, out: &mut Actions) {
        let mut dependents = vec![];
        for (&other, peer) in &mut self.peers {
            if peer
                .pending
                .as_ref()
                .is_some_and(|link| link.depends_on(id))
            {
                peer.pending = None;
            }
            if let Some(link) = peer.active.as_mut().filter(|link| link.depends_on(id))
                && link.disconnect()
            {
                self.streams.video.forget(other);
                dependents.push(other);
                out.push(Action::Forget(other));
            }
        }
        for other in dependents {
            self.chat_disconnected(other);
        }
    }

    pub(super) fn leave(&mut self, out: &mut Actions) {
        self.close_files(out);
        self.chat = chat::Chat::default();
        // 桥上的 Leave 必须赶在与中间成员断开之前发出。
        for direct in [false, true] {
            for peer in self.peers.values_mut() {
                let Some(link) = peer.active.as_mut().filter(|l| l.path().direct() == direct)
                else {
                    continue;
                };
                if let Some(leave) = link.session().and_then(|session| session.leave()) {
                    self.outbound.push(Outbound::new(link.path(), leave));
                }
            }
            self.flush_outbound(out);
        }
        self.peers.clear();
    }
}

#[cfg(test)]
#[path = "sessions_test.rs"]
mod tests;
