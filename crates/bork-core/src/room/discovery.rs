use super::{Action, Actions, Delivery, Path, Room};
use bytes::Bytes;
use std::cmp::Reverse;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

pub(super) const PROBE_INTERVAL: Duration = Duration::from_secs(2);
const HINT_LIMIT: usize = 2048;
const PROBE_BATCH: usize = 16;
const BATCH_INTERVAL: Duration = Duration::from_millis(50);
const FIRST_RETRY: Duration = Duration::from_millis(500);
const PREDICTION_RANGE: u16 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Local,
    Mdns,
    Tracker,
    Topology,
    Recent,
}

#[derive(Clone, Copy, Debug)]
pub struct Hint {
    pub address: SocketAddr,
    pub source: Source,
    pub ttl: Duration,
}

#[derive(Clone, Copy, Debug)]
pub struct Candidate {
    pub source: Source,
    pub expires: Instant,
    pub rounds: u8,
    recent_until: Option<Instant>, // Tracker 续期同一端点时，不能缩短或延长近期重试。
    next: Instant,
    predict_at: Instant,
    interval: Duration,
}

pub(super) fn normalize(address: SocketAddr) -> SocketAddr {
    match address {
        SocketAddr::V6(a) if a.ip().to_ipv4_mapped().is_some() => {
            SocketAddr::new(a.ip().to_canonical(), a.port())
        }
        _ => address,
    }
}

pub(super) fn valid_address(addr: SocketAddr) -> bool {
    if addr.port() == 0 || addr.ip().is_multicast() || addr.ip().is_unspecified() {
        return false;
    }
    match addr {
        SocketAddr::V4(addr) => !addr.ip().is_broadcast() && !addr.ip().is_link_local(),
        SocketAddr::V6(addr) => !addr.ip().is_unicast_link_local() || addr.scope_id() != 0,
    }
}

/// 网卡、网关、STUN、Tracker 和跨公网的拓扑共用这个边界。
pub fn public_endpoint(addr: SocketAddr) -> bool {
    let addr = normalize(addr);
    if !valid_address(addr) || addr.ip().is_loopback() {
        return false;
    }
    match addr.ip() {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            !ip.is_private()
                && a != 0
                && a < 240
                && !(a == 100 && (64..128).contains(&b))
                && !(a == 198 && (18..=19).contains(&b))
        }
        IpAddr::V6(ip) => !ip.is_unique_local() && !ip.is_unicast_link_local(),
    }
}

impl Room {
    pub(super) fn add_hint(&mut self, hint: Hint, out: &mut Actions) {
        if let Some(addr) = self.record_hint(hint) {
            self.check_direct(addr, out);
            self.schedule_hint(self.hints[&addr].next);
        }
    }

    pub(super) fn tracker_hints(&mut self, addrs: Vec<SocketAddr>) {
        for address in addrs {
            let hint = Hint {
                address,
                source: Source::Tracker,
                ttl: Duration::from_secs(60),
            };
            if self.record_hint(hint).is_some() {
                self.schedule_hint(self.now);
            }
        }
    }

    pub(super) fn remember_path(&mut self, addr: SocketAddr) {
        // 实际连通的端口可能从未在 Tracker 出现。只在失联时短期保留。
        self.record_hint(Hint {
            address: addr,
            source: Source::Recent,
            ttl: 2 * super::topology::TTL,
        });
        self.retry_direct(addr);
    }

    pub(super) fn retry_direct(&mut self, addr: SocketAddr) {
        if let Some(hint) = self.hints.get_mut(&addr) {
            hint.next = self.now;
            hint.interval = Duration::ZERO;
            self.schedule_hint(self.now);
        }
    }

    fn schedule_hint(&mut self, when: Instant) {
        self.next_hint = Some(self.next_hint.map_or(when, |next| next.min(when)));
    }

    fn record_hint(&mut self, hint: Hint) -> Option<SocketAddr> {
        let address = normalize(hint.address);
        if hint.source == Source::Tracker && !public_endpoint(address) {
            return None;
        }
        if !valid_address(address) || self.local_addresses.contains(&address) || hint.ttl.is_zero()
        {
            return None;
        }
        let expires = self.now + hint.ttl;
        let recent = (hint.source == Source::Recent).then_some(expires);
        if let Some(prev) = self
            .hints
            .get_mut(&address)
            .filter(|h| h.expires > self.now)
        {
            // 重复公告只续期。同一端点可从拓扑升级为 Tracker 提示，保留预测轮数。
            if prev.source == hint.source
                || prev.source == Source::Topology
                || hint.source == Source::Recent
                || (prev.source == Source::Recent && hint.source == Source::Tracker)
            {
                prev.source = hint.source;
                prev.expires = expires;
                prev.recent_until = recent.or(prev.recent_until);
            }
            return None;
        }
        if !self.make_space(hint.source) {
            return None;
        }
        self.hints.insert(
            address,
            Candidate {
                source: hint.source,
                expires,
                recent_until: recent,
                rounds: 0,
                next: self.now,
                interval: Duration::ZERO,
                predict_at: self.now + FIRST_RETRY,
            },
        );
        Some(address)
    }

    fn make_space(&mut self, source: Source) -> bool {
        if self.hints.len() < HINT_LIMIT {
            return true;
        }
        let victim = self
            .hints
            .iter()
            .filter(|(_, h)| {
                h.expires <= self.now
                    || (source != Source::Tracker
                        && matches!(h.source, Source::Tracker | Source::Topology))
            })
            .min_by_key(|(_, h)| h.expires)
            .map(|(a, _)| *a);
        victim.is_some_and(|addr| self.hints.remove(&addr).is_some())
    }

    fn has_path(&self, addr: SocketAddr) -> bool {
        self.peers.values().any(|peer| {
            peer.active
                .iter()
                .filter(|link| link.rtt().is_some())
                .chain(&peer.pending)
                .any(|link| link.accepts(Path::Direct(addr)))
        })
    }

    // 与 Hello 重试共用两秒时钟。优先让其他出口也获得首轮机会。
    pub(super) fn predict(&mut self, out: &mut Actions) {
        let next = self
            .hints
            .iter()
            .filter(|(addr, h)| {
                addr.is_ipv4()
                    && h.source == Source::Tracker
                    && h.rounds < 3
                    && h.predict_at <= self.now
                    && h.expires > self.now
                    && !h.interval.is_zero()
            })
            .filter(|(addr, _)| !self.has_path(**addr))
            .min_by_key(|(addr, h)| (h.rounds, h.predict_at, Reverse(addr.port())));
        let Some((&addr, _)) = next else {
            return;
        };
        let packet = Bytes::copy_from_slice(&self.probe_packet);
        let before = out.len();
        let first = self.predicted_offset(addr);
        let deltas = std::iter::once(first).chain((1..=PREDICTION_RANGE).filter(|&d| d != first));
        for delta in deltas {
            for port in [
                addr.port().checked_add(delta),
                addr.port().checked_sub(delta),
            ]
            .into_iter()
            .flatten()
            {
                let to = SocketAddr::new(addr.ip(), port);
                if port > 0 && !self.known(to) {
                    out.push(Action::Send {
                        to,
                        packet: packet.clone(),
                        delivery: Delivery::Prediction,
                    });
                }
            }
        }
        let hint = self.hints.get_mut(&addr).unwrap();
        if out.len() > before {
            self.predictions += 1;
            hint.rounds += 1;
        }
        // 覆盖刚入房的快速公告和已在房间内的正常公告周期。
        hint.predict_at = self.now + Duration::from_secs(if hint.rounds < 2 { 4 } else { 24 });
    }

    fn predicted_offset(&self, addr: SocketAddr) -> u16 {
        // 对端先探测我方每个公网 IPv4 端点，目的相关的顺序映射会各消耗一个端口。
        // 相邻样本只调整尝试顺序，不能证明这些映射属于同一成员。
        let near = |delta| {
            addr.port().checked_sub(delta).is_some_and(|port| {
                self.hints
                    .get(&SocketAddr::new(addr.ip(), port))
                    .is_some_and(|h| h.source == Source::Tracker && !h.interval.is_zero())
            })
        };
        let step = if !near(1) && near(2) { 2 } else { 1 };
        let announced = self
            .local_addresses
            .iter()
            .filter(|addr| addr.is_ipv4() && public_endpoint(**addr))
            .count()
            .max(1);
        ((announced + 1) * step).min(usize::from(PREDICTION_RANGE)) as u16
    }

    fn known(&self, addr: SocketAddr) -> bool {
        self.local_addresses.contains(&addr)
            || self.hints.contains_key(&addr)
            || self.has_path(addr)
    }

    pub(super) fn probe_hints(&mut self, out: &mut Actions) {
        self.hints.retain(|_, hint| hint.expires > self.now);
        let mut due: Vec<_> = self
            .hints
            .iter()
            .filter(|(_, hint)| hint.next <= self.now)
            .map(|(&addr, hint)| (hint.next, addr))
            .collect();
        // 优先最早排队的地址，避免列表前部的重试挤掉末尾的首发。
        if due.len() > PROBE_BATCH {
            due.select_nth_unstable(PROBE_BATCH);
            due.truncate(PROBE_BATCH);
        }
        due.sort_unstable();
        for (_, addr) in due {
            self.check_direct(addr, out);
        }
        self.next_hint = self
            .hints
            .values()
            .map(|hint| hint.next.min(hint.expires))
            .min()
            .map(|next| next.max(self.now + BATCH_INTERVAL));
    }

    fn check_direct(&mut self, addr: SocketAddr, out: &mut Actions) {
        let active = self.has_path(addr);
        let hint = self.hints.get_mut(&addr).unwrap();
        hint.interval = if hint.interval.is_zero() {
            match hint.source {
                Source::Tracker | Source::Recent | Source::Topology => FIRST_RETRY,
                _ => PROBE_INTERVAL,
            }
        } else {
            // 等待握手时不重复发探测，也不要把下一次机会推到握手超时很久以后。
            let limit = if hint.recent_until.is_some_and(|until| self.now < until) {
                PROBE_INTERVAL
            } else {
                Duration::from_secs(8)
            };
            (hint.interval * 2).min(limit)
        };
        hint.next = self.now + hint.interval;
        if !active {
            self.probe(Path::Direct(addr), out);
        }
    }

    pub(super) fn probe(&mut self, path: Path, out: &mut Actions) {
        self.route(path, Bytes::copy_from_slice(&self.probe_packet), false, out);
    }
}
