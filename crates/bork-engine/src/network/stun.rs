use super::{Event, Events, public};
use bytes::Bytes;
use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::{Duration, Instant};

const COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];
pub(super) const PERIOD: Duration = Duration::from_secs(20);
const RTO: Duration = Duration::from_millis(500);
const SERVERS_PER_FAMILY: usize = 4;

#[derive(Clone, Copy)]
pub(super) enum Attempt {
    Initial,
    Retry,
}

pub(super) async fn discover(index: usize, server: String, listen: SocketAddr, tx: Events) {
    let mut timer = tokio::time::interval(PERIOD);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut offset = 0;
    loop {
        timer.tick().await;
        let addrs = tokio::net::lookup_host(&server).await;
        let servers = targets(addrs.into_iter().flatten(), listen, offset);
        if tx
            .send(Event::StunDns(index, !servers.is_empty()))
            .await
            .is_err()
        {
            return;
        }
        if servers.is_empty() {
            continue;
        }
        offset += SERVERS_PER_FAMILY;
        // RFC 8489 §6.2.1。已有周期性刷新，本轮只补发两次，复用原事务 ID。
        for (delay, attempt) in [
            (Duration::ZERO, Attempt::Initial),
            (RTO, Attempt::Retry),
            (RTO * 2, Attempt::Retry),
        ] {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            for &addr in &servers {
                if tx.send(Event::Binding(addr, attempt)).await.is_err() {
                    return;
                }
            }
        }
    }
}

fn targets(
    addrs: impl IntoIterator<Item = SocketAddr>,
    listen: SocketAddr,
    offset: usize,
) -> Vec<SocketAddr> {
    let mut families = [BTreeSet::new(), BTreeSet::new()];
    let dual_stack = listen.is_ipv6() && listen.ip().is_unspecified();
    for addr in addrs {
        let addr = SocketAddr::new(addr.ip().to_canonical(), addr.port());
        if dual_stack || listen.is_ipv6() == addr.is_ipv6() {
            families[usize::from(addr.is_ipv6())].insert(addr);
        }
    }
    // DNS 返回顺序可能变化。按稳定顺序轮换，避免长期只访问排在前面的服务器。
    let mut selected = Vec::new();
    for family in &families {
        let start = offset % family.len().max(1);
        let count = family.len().min(SERVERS_PER_FAMILY);
        selected.extend(family.iter().cycle().skip(start).take(count));
    }
    selected
}

#[derive(Default)]
pub(super) struct Bindings {
    pub dns_errors: BTreeSet<usize>,
    pending: BTreeMap<SocketAddr, ([u8; 12], Instant)>,
    pub mapped: BTreeMap<SocketAddr, Mapping>,
}

pub(super) struct Mapping {
    pub address: SocketAddr,
    received: Instant,
    elapsed: Duration, // 从首次请求算起，重传共用事务 ID，无法区分响应对应哪次发送。
}

impl Bindings {
    pub fn probes(&self) -> BTreeMap<SocketAddr, crate::StunProbe> {
        use crate::StunProbe;
        let mut probes: BTreeMap<_, _> = self
            .mapped
            .iter()
            .map(|(&server, mapping)| (server, StunProbe::Success(mapping.elapsed)))
            .collect();
        for (&server, (_, start)) in &self.pending {
            // 最后一次重传后仍允许迟到响应更新结果，旧映射继续按原期限使用。
            if start.elapsed() >= RTO * 7 {
                probes.insert(server, StunProbe::Timeout);
            } else {
                probes.entry(server).or_insert(StunProbe::Waiting);
            }
        }
        probes
    }

    fn pending_token(&self, addr: SocketAddr) -> Option<&[u8; 12]> {
        let (token, start) = self.pending.get(&addr)?;
        (start.elapsed() <= PERIOD).then_some(token)
    }

    pub fn request(&mut self, addr: SocketAddr, attempt: Attempt) -> Option<Bytes> {
        let token = match attempt {
            Attempt::Initial => {
                let mut token = [0; 12];
                getrandom::fill(&mut token).ok()?;
                self.pending.insert(addr, (token, Instant::now()));
                token
            }
            Attempt::Retry => *self.pending_token(addr)?,
        };
        let mut message = vec![0, 1, 0, 0];
        message.extend_from_slice(&COOKIE);
        message.extend_from_slice(&token);
        Some(message.into())
    }

    pub fn accept(&mut self, addr: SocketAddr, bytes: &[u8]) -> bool {
        let Some(expected) = self.pending_token(addr) else {
            return false;
        };
        let Some(candidate) = response(bytes, expected).filter(|addr| public(*addr)) else {
            return false;
        };
        let (_, start) = self.pending.remove(&addr).unwrap();
        let received = Instant::now();
        let last = self.mapped.insert(
            addr,
            Mapping {
                address: candidate,
                received,
                elapsed: received - start,
            },
        );
        last.is_none_or(|old| old.address != candidate)
    }

    pub fn expire(&mut self) -> bool {
        self.pending.retain(|_, (_, time)| time.elapsed() <= PERIOD);
        let count = self.mapped.len();
        self.mapped
            .retain(|_, mapping| mapping.received.elapsed() < 3 * PERIOD);
        self.mapped.len() != count
    }
}

fn response(packet: &[u8], token: &[u8; 12]) -> Option<SocketAddr> {
    let (header, mut fields) = packet.split_first_chunk::<20>()?;
    if header[..2] != [1, 1] || header[4..8] != COOKIE || &header[8..20] != token {
        return None;
    }
    if u16::from_be_bytes([header[2], header[3]]) as usize != fields.len() {
        return None;
    }
    let mut mapped = None;
    while !fields.is_empty() {
        let ([a, b, c, d], rest) = fields.split_first_chunk::<4>()?;
        let size = u16::from_be_bytes([*c, *d]) as usize;
        fields = rest.get(size.next_multiple_of(4)..)?;
        let value = rest.get(..size)?;
        match u16::from_be_bytes([*a, *b]) {
            0x20 => return decode(value, &header[4..]),
            1 => mapped = decode(value, &[0; 16]),
            _ => {}
        }
    }
    mapped
}

fn decode(value: &[u8], mask: &[u8]) -> Option<SocketAddr> {
    let ([0, family, a, b], data) = value.split_first_chunk::<4>()? else {
        return None;
    };
    let port = u16::from_be_bytes([*a ^ mask[0], *b ^ mask[1]]);
    let mut address = [0; 16];
    for ((byte, raw), key) in address.iter_mut().zip(data).zip(mask) {
        *byte = *raw ^ *key;
    }
    let ip = match (*family, data.len()) {
        (1, 4) => Ipv4Addr::from(<[u8; 4]>::try_from(&address[..4]).ok()?).into(),
        (2, 16) => Ipv6Addr::from(address).to_canonical(),
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

#[cfg(test)]
#[path = "stun_test.rs"]
mod tests;
