use super::*;
use protocol::{BRIDGE, BRIDGE_LOW, HELLO, PROBE, RELIABLE, Session};

const SEND_BUDGET: usize = 32;
const SEND_INTERVAL: Duration = Duration::from_millis(1);

pub(super) struct BulkBudget {
    slots: usize, // 本机待发队列的剩余位置。
    batch: Duration,
    pub(super) rate: usize, // 文件、历史和图片共享的发送速率，单位为字节每秒。
    audio: bool,
}

impl Default for BulkBudget {
    fn default() -> Self {
        Self {
            slots: usize::MAX,
            rate: 0,
            batch: Duration::ZERO,
            audio: false,
        }
    }
}

impl BulkBudget {
    pub(super) fn payload(&self, voice_paths: usize) -> usize {
        if !self.audio {
            return protocol::MSS;
        }
        // 用约 16 ms 的发送额度限制一个文件包。首块排队时可能还没有速率测量。
        let budget = self.rate * 16 / 1000;
        if voice_paths == 1 {
            // 单路语音还能在很窄的上行工作。给 IP、UDP 和可靠分片的包头预留约 100 字节。
            budget.saturating_sub(100).clamp(208, protocol::MSS)
        } else {
            // 多个第一跳已需较大带宽。分片过小反而会增加包头和确认开销。
            budget.clamp(256, protocol::MSS)
        }
    }

    fn window(&self, peer: &Peer) -> usize {
        if self.slots == 0 {
            return 0;
        }
        if self.rate == 0 {
            return usize::MAX;
        }
        // 本机队列和已发分片共用窗口。按平均半批的排队时间估计，短路径至少能发完一批。
        let rtt = peer
            .active
            .as_ref()
            .and_then(Link::min_rtt)
            .unwrap_or_default();
        let span = (rtt + self.batch / 2).max(self.batch);
        let bytes = span.as_millis() * self.rate as u128 / 1000;
        let packets = bytes.div_ceil(protocol::MAX_DATAGRAM as u128);
        // 往返时间长但稳定时，一律用在途字节预算和确认窗口限制，不另设通话包数上限。
        packets.clamp(2, reliable::MAX_IN_FLIGHT as u128) as usize * protocol::MSS
    }
}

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
        if peer.transport().map(Link::path) != Some(path) {
            return;
        }
        let ready = peer.ready();
        let link = peer.active.as_mut().unwrap();
        let Some(body) = link.session().and_then(|s| s.open_data(data)) else {
            return;
        };
        // 其他通道可能早于成员声明或确认到达。必须在组装和 ACK 前拦下，留给对端重传。
        if !ready && (kind != RELIABLE || !Reliable::is_member_frame(&body)) {
            return;
        }
        link.last_rx = self.now;
        match kind {
            RELIABLE => {
                self.receive_reliable(id, body, out);
                // 声明和对方的确认都可能先到，最后到达的一方只启动一次业务。
                if !ready && self.peers[&id].ready() {
                    self.session_ready(id, out);
                }
            }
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
            if peer.transport().is_some() || peer.pending.as_ref().is_some_and(|l| l.accepts(path))
            {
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
        let active = self
            .peers
            .iter()
            .filter_map(|(&id, p)| Some((id, p.path()?)))
            .collect::<Vec<_>>();
        for (id, path) in self.topology.targets(self.now, self.local, &active) {
            let payload = topology::encode(&self.local_addresses, &active, id, path);
            self.peers
                .get_mut(&id)
                .unwrap()
                .reliable
                .queue(Channel::Topology, payload);
            self.next_reliable = Some(self.now);
        }
    }

    pub(super) fn finish_fanout(&mut self) {
        // 听众本人原先承担转发时，撤销生效前仍只接受源直发包。
        // 一组丢失确认不应让其他组也继续收两份。
        let pending = |id: &PeerId| {
            self.peers
                .get(id)
                .is_some_and(|p| p.reliable.pending(Channel::Fanout))
        };
        self.temporary_direct
            .retain(|listener, via| pending(listener) || pending(via));
    }

    pub(super) fn publish_fanout(&mut self, out: &mut Actions) {
        self.finish_fanout();
        let next = topology::fanout(self.local, &self.peers, self.now);
        self.temporary_direct
            .retain(|id, via| next.get(via).is_some_and(|group| group.contains(id)));
        for (&id, peer) in &mut self.peers {
            let ids = next.get(&id).map_or(&[][..], Vec::as_slice);
            let previous = self.fanout.get(&id).map_or(&[][..], Vec::as_slice);
            // 同一会话改走桥接或暂时失联也要排队撤销旧分配。两边都没有任务时无需发包。
            if !peer.ready() || previous == ids {
                continue;
            }
            // 原来由同一成员分发的听众无需直发。保留之前尚在确认的变更。
            self.temporary_direct.extend(
                ids.iter()
                    .filter(|target| !previous.contains(target))
                    .map(|&target| (target, id)),
            );
            peer.reliable
                .queue(Channel::Fanout, topology::encode_assignment(ids));
            self.next_reliable = Some(self.now);
        }
        if next.is_empty() != self.fanout.is_empty() {
            out.push(Action::VoiceTargets(!next.is_empty()));
        }
        self.fanout = next;
        self.fanout_dirty = false;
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
        let base = peer
            .active
            .as_ref()
            .and_then(Link::min_rtt)
            .unwrap_or_default();
        let result = peer.reliable.receive(body, self.now, base);
        // 等待对方确认共享参数时不会向它发送画面。初始或中途加入的成员可能已错过关键帧。
        if awaiting_screen
            && !peer.reliable.pending(Channel::Screen)
            && self.streams.screen.is_some_and(|s| !s.paused)
        {
            out.push(Action::RequestKeyFrame);
        }
        // 纯 ACK 也可能释放发送额度或使下一份状态入队。合并同批到达的确认，
        // 避免逐包遍历整个房间，同时不能一直等到旧的重传时间。
        if let Some(due) = peer
            .reliable
            .next_send(self.now, self.bulk_budget.window(peer))
        {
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
                Channel::Chat | Channel::ChatData => self.receive_chat(id, channel, message, out),
                Channel::Fanout => {
                    if let Some(ids) = topology::decode_assignment(&message, self.local) {
                        self.peers.get_mut(&id).unwrap().forward_to = ids;
                    }
                }
            }
        }
    }

    fn receive_member(&mut self, id: PeerId, payload: &[u8], out: &mut Actions) {
        let peer = self.peers.get_mut(&id).unwrap();
        if let Some(client) = &peer.client {
            // 对方可能已收到确认，先更新了昵称或静音状态。按序接收，等本机声明确认后再显示。
            if client.update_required().is_none()
                && let Some(member) = MemberState::decode(payload)
                && member != peer.member
            {
                peer.member = member;
                out.push(Action::Changed);
            }
            return;
        }
        if let Some((info, member)) = ClientInfo::decode(payload) {
            if info.update_required().is_some() {
                out.push(Action::Changed);
            }
            peer.client = Some(info);
            peer.member = member;
            // 先发回首次确认。否则后续的拓扑、共享和历史可能先到，白等一次重传。
            self.next_reliable = Some(self.now);
        }
    }

    fn session_ready(&mut self, id: PeerId, out: &mut Actions) {
        self.peers
            .get_mut(&id)
            .unwrap()
            .reliable
            .queue(Channel::Screen, self.streams.state_for(id));
        self.next_reliable = Some(self.now);
        self.announce_sources(id);
        self.start_chat(id);
        self.changed(out);
    }

    /// 暂停期间不开始新的分片计时，也不派发重传。确认与控制消息不受影响。
    pub fn pause_bulk(&mut self) {
        self.bulk_budget.slots = 0;
    }

    /// 有发送队列的宿主在等待下一个事件前更新额度。无额度时只等出口唤醒，不轮询后台传输。
    pub fn set_bulk_budget(&mut self, rate: usize, queued: usize, batch: Duration, audio: bool) {
        let packets = rate * batch.as_millis() as usize / 1000 / protocol::MAX_DATAGRAM;
        let slots = packets.max(1).saturating_sub(queued);
        if self.bulk_budget.slots == 0 && slots > 0 {
            self.next_reliable = Some(self.now);
        }
        self.bulk_budget = BulkBudget {
            slots,
            rate,
            batch,
            audio,
        };
    }

    pub(super) fn poll_reliable(&mut self, out: &mut Actions) {
        let ids: Vec<_> = self
            .peers
            .iter()
            .filter(|(_, p)| p.transport().is_some() && p.reliable.busy())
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
            .filter_map(|id| {
                let peer = &self.peers[id];
                peer.reliable
                    .next_send(self.now, self.bulk_budget.window(peer))
            })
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
        let path = peer.transport()?.path();
        let (low, payload) = peer
            .reliable
            .poll(self.now, self.bulk_budget.window(peer))?;
        if low {
            self.bulk_budget.slots -= 1;
        }
        let packet = peer.active.as_mut()?.session()?.reliable(&payload)?;
        Some(Outbound {
            path,
            packet: packet.into(),
            low,
        })
    }
}
