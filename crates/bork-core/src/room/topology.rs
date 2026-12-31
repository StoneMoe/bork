use super::{Path, Peer, PeerId, public_endpoint, valid_address};
use bytes::{Buf, BufMut, Bytes};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

pub(super) const SMALL_ROOM_PEERS: usize = 7; // 不含本机。
const REFRESH: Duration = Duration::from_secs(10);
const MAX_GROUPS: usize = 50;

pub(super) struct Refresh {
    pub at: Instant,
    group: usize,
    pending: usize, // 拓扑变化后，剩余需要尽快通知的组数。
}

impl Refresh {
    pub fn new(now: Instant) -> Self {
        Self {
            at: now + REFRESH,
            group: 0,
            pending: 0,
        }
    }

    pub fn changed(&mut self, now: Instant) {
        // 加入或离开可能接连发生。保持轮转位置，以免总是发给最前面的几人。
        if self.pending == 0 {
            self.at = now;
        }
        self.pending = MAX_GROUPS;
    }

    pub fn targets<'a>(
        &mut self,
        now: Instant,
        local: PeerId,
        active: &'a [(PeerId, Path)],
    ) -> impl Iterator<Item = (PeerId, Path)> + 'a {
        let groups = if active.len() <= SMALL_ROOM_PEERS {
            1
        } else {
            active.len().min(MAX_GROUPS)
        };
        // 轮换起点随发布者变化，分散接收端的压力。只按已连接成员分组。
        let start = active.partition_point(|(id, _)| *id < local);
        let slot = (start + self.group) % groups;
        self.group = (self.group + 1) % groups;
        self.pending = self.pending.min(groups).saturating_sub(1);
        // 每轮只需唤醒有限次数。发生变化时用较短的周期尽快更新，避免一次挤满出口。
        let cycle = if self.pending > 0 {
            Duration::from_millis(500)
        } else {
            REFRESH
        };
        self.at = now + cycle / groups as u32;
        active.iter().copied().skip(slot).step_by(groups)
    }
}
pub(super) const TTL: Duration = Duration::from_secs(30);

pub(super) fn usable(address: SocketAddr, path: Path) -> bool {
    if public_endpoint(address) {
        return true;
    }
    // 桥的局域网与最终接收者的局域网可能不同。
    let Path::Direct(from) = path else {
        return false;
    };
    if !valid_address(address) {
        return false;
    }
    match (address.ip(), from.ip()) {
        (IpAddr::V4(ip), IpAddr::V4(other)) => ip.is_private() && other.is_private(),
        (IpAddr::V6(ip), IpAddr::V6(other)) => ip.is_unique_local() && other.is_unique_local(),
        _ => false,
    }
}

fn put_address(dest: &mut Vec<u8>, address: SocketAddr) {
    dest.push(if address.is_ipv4() { 4 } else { 6 });
    dest.put_u16(address.port());
    match address.ip() {
        IpAddr::V4(ip) => dest.extend_from_slice(&ip.octets()),
        IpAddr::V6(ip) => dest.extend_from_slice(&ip.octets()),
    }
}

fn read_addresses(mut input: &[u8], list: &mut Vec<SocketAddr>) -> Option<usize> {
    let before = input.len();
    let count = input.try_get_u16().ok()?;
    for _ in 0..count {
        let family = input.try_get_u8().ok()?;
        let port = input.try_get_u16().ok()?;
        let ip: IpAddr = match family {
            4 => std::net::Ipv4Addr::from(input.try_get_u32().ok()?).into(),
            6 => std::net::Ipv6Addr::from(input.try_get_u128().ok()?).to_canonical(),
            _ => return None,
        };
        if port == 0 {
            return None;
        }
        list.push(SocketAddr::new(ip, port));
    }
    Some(before - input.len())
}

pub(super) fn encode(
    local: &BTreeSet<SocketAddr>,
    active: &[(PeerId, Path)],
    recipient: PeerId,
    path: Path,
) -> Bytes {
    let mut encoded = vec![0; 2];
    let mut count = 0u16;
    for &addr in local
        .iter()
        .filter(|&&addr| usable(addr, path))
        .take(u16::MAX as usize)
    {
        put_address(&mut encoded, addr);
        count += 1;
    }
    encoded[..2].copy_from_slice(&count.to_be_bytes());
    for &(id, member) in active {
        let Path::Direct(addr) = member else { continue };
        if id == recipient {
            continue;
        }
        encoded.extend_from_slice(id.as_bytes());
        let show = usable(addr, path);
        encoded.put_u16(show.into());
        if show {
            put_address(&mut encoded, addr);
        }
    }
    encoded.into()
}

pub(super) struct Topology {
    pub candidates: Vec<SocketAddr>,
    pub own_count: usize, // 首段是发送者自己的端点，后续是它观察到的邻居。
    pub neighbors: BTreeSet<PeerId>,
}

pub(super) fn decode(mut input: &[u8]) -> Option<Topology> {
    let mut candidates = vec![];
    let mut neighbors = BTreeSet::new();
    input.advance(read_addresses(input, &mut candidates)?);
    let own_count = candidates.len();
    while !input.is_empty() {
        let (id, tail) = input.split_first_chunk::<16>()?;
        neighbors.insert(PeerId::from_bytes(*id)?);
        input = &tail[read_addresses(tail, &mut candidates)?..];
    }
    Some(Topology {
        candidates,
        own_count,
        neighbors,
    })
}

pub(super) fn encode_assignment(ids: &[PeerId]) -> Bytes {
    let mut bytes = Vec::with_capacity(4 + 16 * ids.len());
    put_assignment(&mut bytes, ids);
    bytes.into()
}

pub(super) fn put_assignment(bytes: &mut Vec<u8>, ids: &[PeerId]) {
    bytes.put_u32(ids.len() as u32);
    for id in ids {
        bytes.extend_from_slice(id.as_bytes());
    }
}

pub(super) fn decode_assignment(mut input: &[u8], local: PeerId) -> Option<Vec<PeerId>> {
    let count = input.try_get_u32().ok()? as usize;
    if count.checked_mul(16)? != input.len() {
        return None;
    }
    let mut ids = BTreeSet::new();
    for raw in input.as_chunks::<16>().0 {
        let id = PeerId::from_bytes(*raw)?;
        if id != local {
            ids.insert(id);
        }
    }
    Some(ids.into_iter().collect())
}

/// 优先选择在转发额度内能覆盖最多新听众的直连成员。
pub(super) fn fanout(
    local: PeerId,
    peers: &BTreeMap<PeerId, Peer>,
    now: Instant,
) -> BTreeMap<PeerId, Vec<PeerId>> {
    let mut plan: BTreeMap<PeerId, Vec<PeerId>> = BTreeMap::new();
    let mut direct = Vec::new();
    for (&id, peer) in peers {
        match peer.path() {
            Some(Path::Direct(_)) => {
                direct.push((id, peer));
            }
            Some(Path::Bridge { via, .. }) => {
                // 活动桥接路径已验证，另一条尚未确认的拓扑声明不能代替它。
                plan.entry(via).or_default().push(id);
            }
            None => {}
        }
    }
    // 小房间先减少一跳的排队和绕路。只通过桥接可达的成员保留上面的分配。
    if direct.len() + plan.values().map(Vec::len).sum::<usize>() <= SMALL_ROOM_PEERS {
        for (id, _) in direct {
            plan.entry(id).or_default();
        }
        return plan;
    }
    // 每个第一跳还可覆盖若干听众。将可选转发上限设为 √(n−1)，
    // 使全互连时发言者和最忙转发者发送的副本数相近。必要桥接先占用额度。
    let limit = direct.len().saturating_sub(1).isqrt();
    // 从本机之后选转发者，从本机之前反向分配听众。大多数听众加入或离开时，
    // 已经在转发的成员能继续承担原有工作，不必让后续所有人一起切换角色。
    let start = direct.partition_point(|(id, _)| *id < local);
    direct.rotate_left(start);
    let mut uncovered = direct
        .iter()
        .rev()
        .map(|&(id, _)| id)
        .filter(|id| !plan.contains_key(id))
        .collect::<Vec<_>>();
    while let Some((via, peer)) = forwarder(&direct, &uncovered, &plan, limit, now) {
        let assigned = plan.entry(via).or_default();
        uncovered.retain(|&id| {
            if id == via {
                return false;
            }
            if assigned.len() >= limit || !peer.claims(id, now) {
                return true;
            }
            assigned.push(id);
            false
        });
    }
    // 转发者已经从源收到一份，不能再被其他转发者覆盖。
    let selected = plan.keys().copied().collect::<BTreeSet<_>>();
    for targets in plan.values_mut() {
        targets.retain(|id| !selected.contains(id));
    }
    plan
}

fn forwarder<'a>(
    direct: &[(PeerId, &'a Peer)],
    uncovered: &[PeerId],
    plan: &BTreeMap<PeerId, Vec<PeerId>>,
    limit: usize,
    now: Instant,
) -> Option<(PeerId, &'a Peer)> {
    if uncovered.is_empty() {
        return None;
    }
    let mut best = None;
    let mut best_count = 0;
    for &(id, peer) in direct {
        let spare = limit.saturating_sub(plan.get(&id).map_or(0, Vec::len));
        let forward = uncovered
            .iter()
            .filter(|&&target| target != id && peer.claims(target, now))
            .take(spare)
            .count();
        let count = forward + usize::from(uncovered.contains(&id));
        if count == limit + 1 {
            return Some((id, peer));
        }
        if count > best_count {
            best = Some((id, peer));
            best_count = count;
        }
    }
    best
}

pub(super) fn screen_fanout(
    peers: &BTreeMap<PeerId, Peer>,
    screen: super::Screen,
    now: Instant,
) -> BTreeMap<PeerId, Vec<PeerId>> {
    let mut plan: BTreeMap<PeerId, Vec<PeerId>> = BTreeMap::new();
    let mut direct = Vec::new();
    for (&id, peer) in peers {
        if peer.viewing.stream != screen.stream
            || !peer.viewing.codecs.supports(screen.format.profile)
        {
            continue;
        }
        match peer.path() {
            Some(Path::Direct(_)) => direct.push(id),
            Some(Path::Bridge { via, .. }) => plan.entry(via).or_default().push(id),
            None => {}
        }
    }
    // 仅转发时无需解码。若中转者自己也开始观看，换流前不能再把不兼容的帧交给它。
    plan.retain(|via, _| {
        peers.get(via).is_some_and(|peer| {
            peer.viewing.stream != screen.stream
                || peer.viewing.codecs.supports(screen.format.profile)
        })
    });
    // 视频单路带宽大，避免让同一人给几十个观看者转发。全互连时两跳各发约 √N 份。
    let limit = direct.len().isqrt();
    for id in direct {
        if plan.contains_key(&id) {
            continue;
        }
        let relay = plan.iter_mut().find(|(via, targets)| {
            limit >= 2
                && targets.len() < limit
                && peers.get(via).is_some_and(|peer| peer.claims(id, now))
        });
        if let Some((_, targets)) = relay {
            targets.push(id);
        } else {
            plan.entry(id).or_default();
        }
    }
    plan
}
