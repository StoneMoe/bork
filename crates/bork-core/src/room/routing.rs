use super::*;
use protocol::{BRIDGE, BRIDGE_LOW, HELLO, PROBE, RELIABLE, Session};

const SEND_BUDGET: usize = 32;
const SEND_INTERVAL: Duration = Duration::from_millis(1);

impl Room {
    pub(super) fn flush_outbound(&mut self, out: &mut Actions) {
        let mut entries = std::mem::take(&mut self.outbound);
        for item in entries.drain(..) {
            self.route(item.path, item.packet, item.low, out);
        }
        self.outbound = entries;
    }

    pub(super) fn route(&mut self, path: Path, packet: Bytes, low: bool, out: &mut Actions) {
        let delivery = if low {
            Delivery::Low
        } else {
            Delivery::Control
        };
        match path {
            Path::Direct(to) => out.push(Action::Send {
                to,
                packet,
                delivery,
            }),
            Path::Bridge { via, target } => self.wrap(via, target, &packet, low, out),
        }
    }

    fn active_session(&mut self, id: PeerId) -> Option<(SocketAddr, &mut Session)> {
        let peer = self.peers.get_mut(&id)?;
        Some((peer.direct()?, peer.active.as_mut()?.session()?))
    }

    fn wrap(
        &mut self,
        next_hop: PeerId,
        target: PeerId,
        inner: &[u8],
        low: bool,
        out: &mut Actions,
    ) {
        let Some((to, session)) = self.active_session(next_hop) else {
            return;
        };
        let Some(packet) = session.bridge(target, inner, low) else {
            return;
        };
        let delivery = if low {
            Delivery::Low
        } else {
            Delivery::Control
        };
        out.push(Action::Send {
            to,
            packet: packet.into(),
            delivery,
        });
    }

    fn origin(&self, inner: &[u8]) -> Option<PeerId> {
        match protocol::packet_kind(inner)? {
            PROBE => self.keys.parse_probe(inner),
            HELLO => Some(self.keys.parse_hello(inner)?.peer_id()),
            _ => Some(self.find_session(inner, None)?.0),
        }
    }

    pub(super) fn session_data(&mut self, kind: u8, path: Path, data: &[u8], out: &mut Actions) {
        let Some((id, false)) = self.find_session(data, Some(path)) else {
            return;
        };
        let peer = self.peers.get_mut(&id).unwrap();
        if peer.path() != Some(path) {
            return;
        }
        let link = peer.active.as_mut().unwrap();
        let Some(body) = link.session().and_then(|s| s.open_data(data)) else {
            return;
        };
        link.last_rx = self.now;
        match kind {
            RELIABLE => self.receive_reliable(id, body, out),
            BRIDGE | BRIDGE_LOW if path.direct() => self.bridge(id, kind == BRIDGE_LOW, body, out),
            _ => {}
        }
    }

    fn bridge(&mut self, via: PeerId, low: bool, body: Bytes, out: &mut Actions) {
        let Some((target, inner)) = protocol::bridge_body(body, low) else {
            return;
        };
        if target == via {
            return;
        }
        if target != self.local {
            // 只允许转交给已认证的直连目标。中间成员不能解开端到端的会话包。
            return self.wrap(target, target, &inner, low, out);
        }
        let Some(origin) = self
            .origin(&inner)
            .filter(|id| *id != via && *id != self.local)
        else {
            return;
        };
        self.packet(
            Path::Bridge {
                via,
                target: origin,
            },
            &inner,
            out,
        );
    }

    pub(super) fn probe_bridges(&mut self, out: &mut Actions) {
        let mut routes = BTreeMap::new();
        for (&via, peer) in &self.peers {
            if peer.direct().is_none() || peer.expires.is_none_or(|t| t <= self.now) {
                continue;
            }
            for &target in &peer.neighbors {
                routes.entry(target).or_insert(via);
            }
        }
        for (target, via) in routes {
            let path = Path::Bridge { via, target };
            let Some(peer) = self.peers.get_mut(&target) else {
                self.probe(path, out);
                continue;
            };
            if peer.path().is_some() || peer.pending.as_ref().is_some_and(|l| l.accepts(path)) {
                continue;
            }
            if let Some(link) = peer.pending.as_mut().or(peer.active.as_mut()) {
                link.announce(path, self.now, &mut self.outbound);
            } else {
                self.probe(path, out);
            }
        }
    }

    pub(super) fn publish_topology(&mut self) {
        let direct = self
            .peers
            .iter()
            .filter_map(|(&id, p)| Some((id, p.direct()?)))
            .collect::<BTreeMap<_, _>>();
        for (&id, peer) in &mut self.peers {
            let Some(path) = peer.path() else {
                continue;
            };
            let payload = topology::encode(&self.local_addresses, &direct, id, path);
            peer.reliable.queue(Channel::Topology, payload);
            self.next_reliable = Some(self.now);
        }
        self.next_topology = self.now + topology::REFRESH;
    }

    pub(super) fn publish_fanout(&mut self, out: &mut Actions) {
        let next = topology::fanout(self.local, &self.peers, self.now);
        for (&id, peer) in &mut self.peers {
            if peer.direct().is_none() {
                continue;
            }
            if !next.contains_key(&id) && !self.fanout.contains_key(&id) {
                continue;
            }
            let ids = next.get(&id).map_or(&[][..], Vec::as_slice);
            peer.reliable
                .queue(Channel::Fanout, topology::encode_assignment(ids));
            self.next_reliable = Some(self.now);
        }
        if next.is_empty() != self.fanout.is_empty() {
            out.push(Action::VoiceTargets(!next.is_empty()));
        }
        self.fanout = next;
        self.fanout_dirty = false;
        self.fanout_at = self.now + Duration::from_secs(1);
    }

    fn receive_topology(&mut self, id: PeerId, data: &[u8], out: &mut Actions) {
        let Some(mut claim) = topology::decode(data) else {
            return;
        };
        claim.neighbors.remove(&id);
        claim.neighbors.remove(&self.local);
        let peer = self.peers.get_mut(&id).unwrap();
        self.fanout_dirty |= peer.neighbors != claim.neighbors;
        peer.neighbors = claim.neighbors;
        let first = peer.expires.is_none();
        peer.expires = Some(self.now + topology::TTL);
        let Some(path) = peer.path() else {
            return;
        };
        for (index, address) in claim.candidates.into_iter().enumerate() {
            if !topology::usable(address, path) {
                continue;
            }
            // 首次跨桥交换时，双方都在收发。提前重试已经进入退避的端点。
            if first && !path.direct() && index < claim.own_count {
                self.retry_direct(address);
            }
            self.add_hint(
                Hint {
                    address,
                    source: Source::Topology,
                    ttl: topology::TTL,
                },
                out,
            );
        }
    }

    fn receive_reliable(&mut self, id: PeerId, body: Bytes, out: &mut Actions) {
        let peer = self.peers.get_mut(&id).unwrap();
        let awaiting_screen =
            self.streams.viewers.contains_key(&id) && peer.reliable.pending(Channel::Screen);
        let result = peer.reliable.receive(body, self.now);
        // 等待对方确认共享参数时不会向它发送画面。初始或中途加入的成员可能已错过关键帧。
        if awaiting_screen
            && !peer.reliable.pending(Channel::Screen)
            && self.streams.screen.is_some_and(|s| !s.paused)
        {
            out.push(Action::RequestKeyFrame);
        }
        // 纯 ACK 也可能释放发送额度或使下一份状态入队。合并同批到达的确认，
        // 避免逐包遍历整个房间，同时不能一直等到旧的重传时间。
        if let Some(due) = peer.reliable.next_send(self.now) {
            self.next_reliable = Some(match self.next_reliable {
                Some(old) => old.min(due.max(self.now + SEND_INTERVAL)),
                None => due,
            });
        } else if !self.peers.values().any(|p| p.reliable.busy()) {
            self.next_reliable = None;
        }
        let Some((channel, messages)) = result else {
            return;
        };
        for message in messages {
            match channel {
                Channel::Member => self.receive_member(id, &message, out),
                Channel::Topology => self.receive_topology(id, &message, out),
                Channel::Screen => self.receive_screen(id, &message, out),
                Channel::FileControl | Channel::FileData => {
                    self.receive_file(id, channel, message, out)
                }
                Channel::Fanout => {
                    if let Some(ids) = topology::decode_assignment(&message, self.local) {
                        self.peers.get_mut(&id).unwrap().forward_to = ids;
                    }
                }
            }
        }
    }

    fn receive_member(&mut self, id: PeerId, payload: &[u8], out: &mut Actions) {
        if let Some(info) = ClientInfo::decode(payload) {
            self.receive_client(id, info, out);
            return;
        }
        let Some(member) = MemberState::decode(payload) else {
            return;
        };
        let peer = self.peers.get_mut(&id).unwrap();
        if member != peer.member {
            peer.member = member;
            out.push(Action::Changed);
        }
    }

    fn receive_client(&mut self, id: PeerId, info: ClientInfo, out: &mut Actions) {
        let peer = self.peers.get_mut(&id).unwrap();
        if peer.client.is_some() {
            return;
        }
        peer.client = Some(info);
        if peer.supports(Capability::ScreenCodecs) {
            self.sync_screen_codecs(id, out);
        }
        out.push(Action::Changed);
    }

    pub(super) fn poll_reliable(&mut self, out: &mut Actions) {
        let ids: Vec<_> = self
            .peers
            .iter()
            .filter(|(_, p)| p.path().is_some() && p.reliable.busy())
            .map(|(&id, _)| id)
            .collect();
        self.next_reliable = None;
        if ids.is_empty() {
            return;
        }
        let mut idle = 0;
        while self.outbound.len() < SEND_BUDGET && idle < ids.len() {
            let id = ids[self.reliable_cursor % ids.len()];
            self.reliable_cursor = (self.reliable_cursor + 1) % ids.len();
            if let Some(item) = self.poll_peer(id) {
                self.outbound.push(item);
                idle = 0;
            } else {
                idle += 1;
            }
        }
        let full = self.outbound.len() == SEND_BUDGET;
        self.flush_outbound(out);
        self.next_reliable = ids
            .iter()
            .filter_map(|id| self.peers[id].reliable.next_send(self.now))
            .min()
            .map(|at| {
                if full {
                    at.max(self.now + SEND_INTERVAL)
                } else {
                    at
                }
            });
    }

    fn poll_peer(&mut self, id: PeerId) -> Option<Outbound> {
        let peer = self.peers.get_mut(&id)?;
        let path = peer.path()?;
        let (channel, payload) = peer.reliable.poll(self.now)?;
        let packet = peer.active.as_mut()?.session()?.reliable(&payload)?;
        Some(Outbound {
            path,
            packet: packet.into(),
            low: channel == Channel::FileData,
        })
    }
}
