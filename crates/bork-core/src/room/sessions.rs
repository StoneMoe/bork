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
                peer.pending = peer.pending.take().and_then(|link| link.complete(remote));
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
        let result = link.control(path, data, self.now, &mut self.outbound);
        if result.is_some() && !pending {
            self.streams.observe_screen_path(id, link, self.now);
        }
        match result {
            Some(Outcome::Leave) if !pending => self.forget(id, out),
            Some(Outcome::Confirmed) => self.confirmed(id, pending, before, out),
            _ => {}
        }
    }

    fn confirmed(&mut self, id: PeerId, pending: bool, before: Option<Path>, out: &mut Actions) {
        if pending && self.peers[&id].active.is_some() {
            self.end_files(id, out);
        }
        let peer = self.peers.get_mut(&id).unwrap();
        if pending {
            if peer.active.is_some() {
                self.streams.video.forget(id);
                out.push(Action::Forget(id));
            }
            peer.active = peer.pending.take();
            peer.reset_session();
        }
        let path = peer.path();
        if pending || before.is_none() {
            if pending {
                peer.reliable.start_member(self.state.encode());
            } else {
                peer.reliable.queue(Channel::Member, self.state.encode());
            }
            peer.reliable
                .queue(Channel::Screen, self.streams.state_for(id, peer));
            self.next_reliable = Some(self.now);
        }
        if pending || before != path {
            self.changed(out);
        } else {
            out.push(Action::Changed);
        }
    }

    pub(super) fn expire(&mut self, out: &mut Actions) {
        let mut lost = vec![];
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
            if age >= FAILOVER && link.rtt.take().is_some() {
                lost.push((id, link.path()));
            }
            if age >= TIMEOUT {
                peer.active = None;
                out.push(Action::Changed);
            }
        }
        self.peers
            .retain(|_, p| p.active.is_some() || p.pending.is_some());
        for (id, path) in lost {
            if let Path::Direct(addr) = path {
                self.remember_path(addr);
            }
            self.disconnected(id, out);
        }
    }

    fn forget(&mut self, id: PeerId, out: &mut Actions) {
        self.peers.remove(&id);
        for peer in self.peers.values_mut() {
            peer.neighbors.remove(&id);
            peer.forward_to.retain(|target| target != &id);
            peer.viewing.forward.retain(|target| target != &id);
        }
        self.disconnected(id, out);
    }

    fn disconnected(&mut self, id: PeerId, out: &mut Actions) {
        self.end_files(id, out);
        let mut dependents = vec![];
        self.streams.video.forget(id);
        out.push(Action::Forget(id));
        for (&other, peer) in &mut self.peers {
            if peer
                .pending
                .as_ref()
                .is_some_and(|link| link.depends_on(id))
            {
                peer.pending = None;
            }
            if let Some(link) = peer.active.as_mut().filter(|link| link.depends_on(id))
                && link.rtt.take().is_some()
            {
                self.streams.video.forget(other);
                dependents.push(other);
                out.push(Action::Forget(other));
            }
        }
        for other in dependents {
            self.end_files(other, out);
        }
        self.changed(out);
    }

    pub(super) fn leave(&mut self, out: &mut Actions) {
        for entry in self.transfers().filter(|t| !t.status.terminal()) {
            out.push(Action::FileIo(entry.id, FileIo::Close));
        }
        self.files.clear();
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
mod tests {
    use super::*;
    use protocol::{Control, Session};

    fn addr(port: u16) -> SocketAddr {
        ([203, 0, 113, 1], port).into()
    }

    fn receive(room: &mut Room, from: SocketAddr, data: &[u8]) -> Vec<Bytes> {
        let mut out = vec![];
        room.handle(room.now, Input::Packet { from, data }, &mut out);
        out.into_iter()
            .filter_map(|action| match action {
                Action::Send { to, packet, .. } if to == from => Some(packet),
                _ => None,
            })
            .collect()
    }

    fn pending() -> (Room, Session, Bytes) {
        let invite = Invite::new("换路", [7; 32]).unwrap();
        let local = PeerId::from_bytes([2; 16]).unwrap();
        let remote = PeerId::from_bytes([1; 16]).unwrap();
        let mut room = Room::new(&invite, local, [1; 32], Instant::now());
        let mut rng = ChaCha20Rng::from_seed([2; 32]);
        let start = room.keys.initiate(remote, local, &mut rng).unwrap();
        let reply = receive(&mut room, addr(4000), start.hello().packet());
        let hello = room.keys.parse_hello(&reply[0]).unwrap();
        (room, start.finish(hello).unwrap(), reply[1].clone())
    }

    fn pong(remote: &mut Session, ping: &[u8]) -> Vec<u8> {
        let Some(Control::Ping { sequence }) = remote.open_control(ping) else {
            panic!("预期收到已认证的 Ping");
        };
        remote.pong(sequence).unwrap()
    }

    #[test]
    fn later_hellos_do_not_invalidate_a_pending_path() {
        let (mut room, mut remote, _) = pending();
        let ping = receive(&mut room, addr(4001), remote.hello().packet());
        for port in 4002..4010 {
            receive(&mut room, addr(port), remote.hello().packet());
        }
        let response = pong(&mut remote, &ping[0]);
        receive(&mut room, addr(4001), &response);
        assert_eq!(
            room.members().next().unwrap().path,
            Path::Direct(addr(4001))
        );
    }

    #[test]
    fn rebinding_needs_a_fresh_ping_and_a_matching_return_path() {
        let (mut room, mut remote, first) = pending();
        let old = addr(4000);
        let new = addr(4001);
        let other = addr(4002);
        let (_, early) = remote.ping().unwrap();
        assert!(receive(&mut room, new, &early).is_empty());
        receive(&mut room, old, &pong(&mut remote, &first));
        let before = room.members().next().unwrap();
        room.now += PING_INTERVAL;
        let (_, ping) = remote.ping().unwrap();
        let mut bad = ping.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(receive(&mut room, new, &bad).is_empty());
        let challenge = receive(&mut room, new, &ping);
        assert_eq!(challenge.len(), 1);
        assert_eq!(challenge[0].len(), ping.len());
        assert!(receive(&mut room, other, &ping).is_empty());
        let (ping_sequence, crossed) = remote.ping().unwrap();
        let reply = receive(&mut room, new, &crossed);
        assert_eq!(
            remote.open_control(&reply[0]),
            Some(Control::Pong { ping_sequence })
        );
        let response = pong(&mut remote, &challenge[0]);
        receive(&mut room, other, &response);
        assert_eq!(room.members().next().unwrap().path, Path::Direct(old));
        receive(&mut room, new, &response);
        let after = room.members().next().unwrap();
        assert_eq!(after.path, Path::Direct(new));
        assert_eq!(after.session_id, before.session_id);
    }

    fn heartbeat(room: &mut Room, addr: SocketAddr) -> Bytes {
        let mut out = vec![];
        room.handle(room.now + PING_INTERVAL, Input::Tick, &mut out);
        out.into_iter()
            .find_map(|action| match action {
                Action::Send { to, packet, .. } if to == addr && packet[4] == PING => Some(packet),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn simultaneous_checks_converge_when_each_side_prefers_a_different_path() {
        let invite = Invite::new("双栈", [8; 32]).unwrap();
        let now = Instant::now();
        let new = |id| {
            Room::new(
                &invite,
                PeerId::from_bytes([id; 16]).unwrap(),
                [id; 32],
                now,
            )
        };
        let (mut a, mut b) = (new(1), new(2));
        let v4 = addr(4000);
        let v6 = "[2001:db8::1]:4000".parse().unwrap();
        let hello = receive(&mut a, v4, &b.keys.probe(b.local));
        let reply = receive(&mut b, v4, &hello[0]);
        let ping4 = receive(&mut a, v4, &reply[0]);
        let ping6 = receive(&mut a, v6, &reply[0]);
        let other6 = receive(&mut b, v6, &hello[0]);
        let pong4 = receive(&mut b, v4, &ping4[0]);
        let pong6 = receive(&mut b, v6, &ping6[0]);
        let other_pong4 = receive(&mut a, v4, &reply[1]);
        let other_pong6 = receive(&mut a, v6, &other6[0]);
        // 两条路径都可达，首次确认的顺序相反。
        receive(&mut a, v4, &pong4[0]);
        receive(&mut a, v6, &pong6[0]);
        receive(&mut b, v6, &other_pong6[0]);
        receive(&mut b, v4, &other_pong4[0]);
        let from_a = heartbeat(&mut a, v4);
        let from_b = heartbeat(&mut b, v6);
        let check4 = receive(&mut b, v4, &from_a);
        let check6 = receive(&mut a, v6, &from_b);
        let answer4 = receive(&mut a, v4, &check4[0]);
        let answer6 = receive(&mut b, v6, &check6[0]);
        receive(&mut a, v6, &answer6[0]);
        receive(&mut b, v4, &answer4[0]);
        for room in [&a, &b] {
            assert_eq!(room.members().next().unwrap().path, Path::Direct(v4));
        }
    }
}
