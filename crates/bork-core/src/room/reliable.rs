//! 每个会话只有一份拥塞窗口。通道各自编号，有序通道之间不会相互阻塞。
use crate::protocol::{MSS, ReplayWindow};
use bytes::{Buf, BufMut, Bytes};
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

const MAX_FRAGMENTS: usize = 1024;
const MAX_PARTS: usize = 8192;
const MAX_BYTES: usize = 4 << 20;
const CHANNELS: [Channel; 6] = [
    Channel::Topology,
    Channel::Fanout,
    Channel::Member,
    Channel::Screen,
    Channel::FileControl,
    Channel::FileData,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub(super) enum Channel {
    Topology = 1,
    Fanout = 2,
    Member = 3,
    Screen = 4,
    FileControl = 5,
    FileData = 6,
}

impl Channel {
    fn state(self) -> bool {
        matches!(
            self,
            Self::Topology | Self::Fanout | Self::Member | Self::Screen
        )
    }
}

struct Fragment {
    seq: u64,
    index: u16,
    count: u16,
    bytes: Bytes,
}

struct Frame {
    channel: Channel,
    ack: ReplayWindow,
    data: Option<Fragment>,
}

impl Frame {
    fn decode(mut bytes: Bytes) -> Option<Self> {
        if bytes.len() < 30 || bytes.len() > 30 + MSS {
            return None;
        }
        let channel = *CHANNELS.get(bytes.get_u16().checked_sub(1)? as usize)?;
        let seq = bytes.get_u64();
        let index = bytes.get_u16();
        let count = bytes.get_u16();
        let ack = ReplayWindow {
            highest: bytes.get_u64(),
            seen: bytes.get_u64(),
        };
        if !valid_ack(ack) {
            return None;
        }
        let data = if seq == 0 {
            if index != 0 || count != 0 || !bytes.is_empty() {
                return None;
            }
            None
        } else {
            let fragment = Fragment {
                seq,
                index,
                count,
                bytes,
            };
            if !fragment.valid() {
                return None;
            }
            Some(fragment)
        };
        Some(Self { channel, ack, data })
    }

    fn encode(channel: Channel, ack: ReplayWindow, part: Option<&Fragment>) -> Vec<u8> {
        let mut body = Vec::with_capacity(30 + part.map_or(0, |f| f.bytes.len()));
        body.put_u16(channel as u16);
        body.put_u64(part.map_or(0, |f| f.seq));
        body.put_u16(part.map_or(0, |f| f.index));
        body.put_u16(part.map_or(0, |f| f.count));
        body.put_u64(ack.highest);
        body.put_u64(ack.seen);
        if let Some(f) = part {
            body.extend_from_slice(&f.bytes);
        }
        body
    }
}

fn valid_ack(ack: ReplayWindow) -> bool {
    if ack.highest == 0 {
        return ack.seen == 0;
    }
    ack.seen & 1 == 1 && (ack.highest >= 64 || ack.seen >> ack.highest == 0)
}

impl Fragment {
    fn valid(&self) -> bool {
        self.seq > u64::from(self.index)
            && self.index < self.count
            && usize::from(self.count) <= MAX_FRAGMENTS
            && (self.seq - u64::from(self.index))
                .checked_add(u64::from(self.count) - 1)
                .is_some()
            && !self.bytes.is_empty()
    }
}

struct Outgoing {
    data: Fragment,
    sent: Option<Instant>,
    retried: bool,
}

#[derive(Default)]
struct Assembly {
    count: u16,
    parts: BTreeMap<u16, Bytes>,
}

impl Assembly {
    fn complete(&self) -> bool {
        self.parts.len() == usize::from(self.count)
    }

    fn assemble(mut self, used: &mut Budget) -> Bytes {
        if self.count == 1 {
            let bytes = self.parts.pop_first().unwrap().1;
            used.remove(bytes.len());
            return bytes;
        }
        let mut payload = Vec::with_capacity(usize::from(self.count) * MSS);
        for bytes in self.parts.into_values() {
            used.remove(bytes.len());
            payload.extend_from_slice(&bytes);
        }
        payload.into()
    }
}

#[derive(Default)]
struct Budget {
    parts: usize,
    bytes: usize,
}

impl Budget {
    fn reserve(&mut self, count: usize, bytes: usize) -> bool {
        if self.parts + count > MAX_PARTS || self.bytes + bytes > MAX_BYTES {
            return false;
        }
        self.parts += count;
        self.bytes += bytes;
        true
    }

    fn remove(&mut self, size: usize) {
        self.parts -= 1;
        self.bytes -= size;
    }
}

#[derive(Default)]
struct Flow {
    last_sent: u64,
    outbound: VecDeque<Outgoing>,
    ack: ReplayWindow,
    ack_pending: bool,
    delivered: u64,
    inbound: BTreeMap<u64, Assembly>,
}

impl Flow {
    fn queue(&mut self, bytes: Bytes, budget: &mut Budget) -> bool {
        let count = bytes.len().div_ceil(MSS);
        if count == 0 || count > MAX_FRAGMENTS || self.last_sent.checked_add(count as u64).is_none()
        {
            return false;
        }
        if !budget.reserve(count, bytes.len()) {
            return false;
        }
        for index in 0..count {
            let start = index * MSS;
            self.last_sent += 1;
            let data = Fragment {
                seq: self.last_sent,
                index: index as u16,
                count: count as u16,
                bytes: bytes.slice(start..(start + MSS).min(bytes.len())),
            };
            self.outbound.push_back(Outgoing {
                data,
                sent: None,
                retried: false,
            });
        }
        true
    }

    fn receive(&mut self, f: Fragment, channel: Channel, budget: &mut Budget) -> Vec<Bytes> {
        // 即使是已收过的分片也重发 ACK，对方可能没收到上次确认。
        self.ack_pending = true;
        let first = f.seq - u64::from(f.index);
        let ordered = channel != Channel::FileData;
        if !self.ack.permits(f.seq) || (ordered && first <= self.delivered) {
            return vec![];
        }
        if self.inbound.get(&first).is_some_and(|a| a.count != f.count) {
            return vec![];
        }
        if !budget.reserve(1, f.bytes.len()) {
            return vec![];
        }
        let assembly = self.inbound.entry(first).or_default();
        assembly.count = f.count;
        assembly.parts.insert(f.index, f.bytes);
        self.ack.accept(f.seq);
        if !ordered && assembly.complete() {
            return vec![self.inbound.remove(&first).unwrap().assemble(budget)];
        }
        if !ordered {
            return vec![];
        }
        self.deliver(budget)
    }

    fn deliver(&mut self, budget: &mut Budget) -> Vec<Bytes> {
        let mut messages = vec![];
        while let Some(next) = self.delivered.checked_add(1) {
            if !self.inbound.get(&next).is_some_and(Assembly::complete) {
                break;
            }
            let complete = self.inbound.remove(&next).unwrap();
            self.delivered += u64::from(complete.count);
            messages.push(complete.assemble(budget));
        }
        messages
    }

    fn acknowledge(
        &mut self,
        ack: ReplayWindow,
        now: Instant,
        congestion: &mut Congestion,
        budget: &mut Budget,
    ) {
        if ack.highest == 0 {
            return;
        }
        self.outbound.retain(|item| {
            let Some(sent) = item.sent else {
                return true;
            };
            let Some(age) = ack.highest.checked_sub(item.data.seq) else {
                return true;
            };
            if age >= 64 || ack.seen & (1 << age) == 0 {
                return true;
            }
            budget.remove(item.data.bytes.len());
            congestion.acked(item.data.bytes.len(), (!item.retried).then_some(now - sent));
            false
        });
    }

    fn send_window(&self) -> impl Iterator<Item = &Outgoing> {
        let oldest = self.outbound.front().map_or(0, |p| p.data.seq);
        // 不让最新发送的分片把仍在等待 ACK 的分片挤出对端的 64 位窗口。
        self.outbound
            .iter()
            .take_while(move |p| p.data.seq - oldest < 64)
    }

    fn next(
        &mut self,
        channel: Channel,
        now: Instant,
        congestion: &mut Congestion,
    ) -> Option<Vec<u8>> {
        let index = self
            .send_window()
            .position(|p| congestion.send_at(p, now).is_some_and(|at| at <= now));
        let part = index.map(|i| &mut self.outbound[i]);
        if part.is_none() && !self.ack_pending {
            return None;
        }
        self.ack_pending = false;
        let data = part.map(|p| {
            congestion.sent(p, now);
            &p.data
        });
        Some(Frame::encode(channel, self.ack, data))
    }
}

struct Congestion {
    inflight: usize,
    window: usize,
    threshold: usize,
    rto: Duration,
    mean: Option<Duration>,
    deviation: Duration,
    last_loss: Option<Instant>,
}

impl Default for Congestion {
    fn default() -> Self {
        Self {
            inflight: 0,
            window: 4 * MSS,
            threshold: 64 * MSS,
            rto: Duration::from_millis(500),
            mean: None,
            deviation: Duration::ZERO,
            last_loss: None,
        }
    }
}

impl Congestion {
    fn send_at(&self, item: &Outgoing, now: Instant) -> Option<Instant> {
        match item.sent {
            Some(sent) => Some(sent + self.rto),
            None if self.inflight + item.data.bytes.len() <= self.window => Some(now),
            None => None,
        }
    }

    fn sent(&mut self, item: &mut Outgoing, now: Instant) {
        if let Some(sent) = item.sent.replace(now) {
            item.retried = true;
            if self.last_loss.is_none_or(|loss| sent > loss) {
                self.threshold = (self.window / 2).max(2 * MSS);
                self.window = 2 * MSS;
                self.rto = (self.rto * 2).min(Duration::from_secs(5));
                self.last_loss = Some(now);
            }
        } else {
            self.inflight += item.data.bytes.len();
        }
    }

    fn acked(&mut self, size: usize, sample: Option<Duration>) {
        self.inflight -= size;
        let step = if self.window < self.threshold {
            size
        } else {
            (MSS * size / self.window).max(1)
        };
        self.window = (self.window + step).min(64 * MSS);
        let Some(sample) = sample else {
            return;
        };
        self.deviation = match self.mean {
            Some(mean) => (3 * self.deviation + mean.abs_diff(sample)) / 4,
            None => sample / 2,
        };
        let mean = self.mean.map_or(sample, |prev| (7 * prev + sample) / 8);
        self.mean = Some(mean);
        self.rto =
            (mean + 4 * self.deviation).clamp(Duration::from_millis(100), Duration::from_secs(5));
    }
}

#[derive(Default)]
pub(super) struct Reliable {
    flows: [Flow; 6],
    latest: [Option<Bytes>; 4],
    queued: Budget,
    buffered: Budget,
    congestion: Congestion,
    cursor: usize,
}

impl Reliable {
    // 文件正文停等发送。对端已写入整块或用户已取消时，迟到的分片 ACK 不再需要。
    pub fn discard_file(&mut self, outgoing: bool) {
        let data = &mut self.flows[Channel::FileData as usize - 1];
        if outgoing {
            for item in data.outbound.drain(..) {
                self.queued.remove(item.data.bytes.len());
                if item.sent.is_some() {
                    self.congestion.inflight -= item.data.bytes.len();
                }
            }
        } else {
            for (_, assembly) in std::mem::take(&mut data.inbound) {
                for part in assembly.parts.into_values() {
                    self.buffered.remove(part.len());
                }
            }
        }
    }

    // 新会话把成员状态和能力声明一起编号。两者都能立即发送，后续静音更新也不会覆盖声明。
    pub fn start_member(&mut self, state: Bytes) {
        let flow = &mut self.flows[Channel::Member as usize - 1];
        flow.queue(state, &mut self.queued);
        flow.queue(super::ClientInfo::announcement(), &mut self.queued);
    }

    pub fn queue(&mut self, channel: Channel, bytes: Bytes) -> bool {
        let index = channel as usize - 1;
        if channel.state() && self.pending(channel) {
            // 已编号的分片必须发送。还没编号的全量状态只保留最新一份。
            self.latest[index] = Some(bytes);
            return true;
        }
        self.flows[index].queue(bytes, &mut self.queued)
    }

    pub fn pending(&self, channel: Channel) -> bool {
        !self.flows[channel as usize - 1].outbound.is_empty()
    }

    pub fn busy(&self) -> bool {
        self.queued.parts > 0 || self.flows.iter().any(|f| f.ack_pending)
    }

    pub fn next_send(&self, now: Instant) -> Option<Instant> {
        if self.flows.iter().any(|flow| flow.ack_pending) {
            return Some(now);
        }
        self.flows
            .iter()
            .flat_map(Flow::send_window)
            .filter_map(|part| self.congestion.send_at(part, now))
            .min()
    }

    pub fn poll(&mut self, now: Instant) -> Option<(Channel, Vec<u8>)> {
        for offset in 0..CHANNELS.len() {
            let index = (self.cursor + offset) % CHANNELS.len();
            let channel = CHANNELS[index];
            if let Some(bytes) = self.flows[index].next(channel, now, &mut self.congestion) {
                self.cursor = (index + 1) % CHANNELS.len();
                return Some((channel, bytes));
            }
        }
        None
    }

    pub fn receive(&mut self, bytes: Bytes, now: Instant) -> Option<(Channel, Vec<Bytes>)> {
        let frame = Frame::decode(bytes)?;
        let index = frame.channel as usize - 1;
        let flow = &mut self.flows[index];
        flow.acknowledge(frame.ack, now, &mut self.congestion, &mut self.queued);
        if frame.channel.state()
            && flow.outbound.is_empty()
            && let Some(latest) = self.latest[index].take()
        {
            flow.queue(latest, &mut self.queued);
        }
        let part = frame.data?;
        let messages = flow.receive(part, frame.channel, &mut self.buffered);
        Some((frame.channel, messages))
    }
}
