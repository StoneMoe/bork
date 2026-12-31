//! 每个会话只有一份拥塞窗口。通道各自编号，有序通道之间不会相互阻塞。
use super::{TransferId, link::PROBE_GRACE};
use crate::protocol::{MSS, ReplayWindow};
use bytes::{Buf, BufMut, Bytes};
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

const MAX_FRAGMENTS: usize = 1024;
const MAX_PARTS: usize = 8192;
const MAX_BYTES: usize = 4 << 20;
const FILE_GROUPS: usize = 4;
pub(super) const MAX_IN_FLIGHT: usize = FILE_GROUPS * u64::BITS as usize;
const CHANNELS: [Channel; 8] = [
    Channel::Topology,
    Channel::Fanout,
    Channel::Member,
    Channel::Screen,
    Channel::FileControl,
    Channel::FileData,
    Channel::Chat,
    Channel::ChatData,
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
    Chat = 7,
    ChatData = 8,
}

impl Channel {
    fn bulk(self) -> bool {
        matches!(self, Self::FileData | Self::ChatData)
    }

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
    fn accepts_file(&self, request: Option<TransferId>) -> bool {
        // 正文块和清单都以完整的请求标识开头。后续分片先到时允许乱序组装。
        request.is_some_and(|id| self.index != 0 || self.bytes.starts_with(&id.0))
    }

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

#[derive(PartialEq, Eq)]
enum Attempt {
    First,
    LaterAcked, // 对端已经确认更靠后的正文分片，本片仍按原超时等待。
    Retried,
}

struct Outgoing {
    data: Fragment,
    sent: Option<Instant>,
    attempt: Attempt,
}

impl Outgoing {
    fn acknowledge(&mut self, ack: ReplayWindow, bulk: bool) -> bool {
        let Some(age) = ack.highest.checked_sub(self.data.seq) else {
            return false;
        };
        if age < 64 && ack.seen & (1 << age) != 0 {
            return true;
        }
        // 跳过紧邻的一片，给普通乱序留余量。已重传的分片不能再用于 RTT 采样。
        if bulk && age >= 2 && self.attempt == Attempt::First {
            self.attempt = Attempt::LaterAcked;
        }
        false
    }
}

struct Assembly {
    count: u16,
    parts: BTreeMap<u16, Bytes>,
    updated: Instant, // 最近一次加入新分片的时刻。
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
        let mut payload = Vec::with_capacity(self.parts.values().map(Bytes::len).sum());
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

// 只有文件正文使用多组确认。每组仍用一个 64 位位图，按原有报文逐组发回。
// 窗口属于会话，取消文件只清理组装缓冲，不能让迟到的旧分片重新生效。
#[derive(Default)]
struct Receipts {
    groups: Box<[ReplayWindow]>, // 首次收包时才按通道分配。
    pending: u8,                 // 每一位对应一组尚未发出的确认。
    due: Option<Instant>,
}

impl Receipts {
    fn schedule(&mut self, channel: Channel, seq: u64, due: Instant) -> &mut ReplayWindow {
        if self.groups.is_empty() {
            let count = if channel == Channel::FileData {
                FILE_GROUPS
            } else {
                1
            };
            self.groups = vec![ReplayWindow::default(); count].into_boxed_slice();
        }
        let slot = ((seq - 1) / 64 % self.groups.len() as u64) as usize;
        self.pending |= 1 << slot;
        self.due = Some(self.due.map_or(due, |old| old.min(due)));
        &mut self.groups[slot]
    }

    fn take(&mut self, now: Instant) -> ReplayWindow {
        if self.pending == 0 {
            return self.groups.first().copied().unwrap_or_default();
        }
        let slot = self.pending.trailing_zeros() as usize;
        self.pending &= !(1 << slot);
        self.due = (self.pending != 0).then_some(now);
        self.groups[slot]
    }
}

#[derive(Default)]
struct Flow {
    last_sent: u64,
    outbound: VecDeque<Outgoing>,
    receipts: Receipts,
    delivered: u64,
    inbound: BTreeMap<u64, Assembly>,
}

impl Flow {
    fn queue(&mut self, bytes: Bytes, budget: &mut Budget, payload: usize) -> bool {
        let count = bytes.len().div_ceil(payload);
        if count == 0 || count > MAX_FRAGMENTS || self.last_sent.checked_add(count as u64).is_none()
        {
            return false;
        }
        if !budget.reserve(count, bytes.len()) {
            return false;
        }
        for index in 0..count {
            let start = index * payload;
            self.last_sent += 1;
            let data = Fragment {
                seq: self.last_sent,
                index: index as u16,
                count: count as u16,
                bytes: bytes.slice(start..(start + payload).min(bytes.len())),
            };
            self.outbound.push_back(Outgoing {
                data,
                sent: None,
                attempt: Attempt::First,
            });
        }
        true
    }

    fn receive(
        &mut self,
        f: Fragment,
        channel: Channel,
        budget: &mut Budget,
        now: Instant,
        due: Instant,
    ) -> Vec<Bytes> {
        // 即使是已收过的分片也重发 ACK，对方可能没收到上次确认。
        let ack = self.receipts.schedule(channel, f.seq, due);
        let first = f.seq - u64::from(f.index);
        let ordered = channel != Channel::FileData;
        if !ack.permits(f.seq) || (ordered && first <= self.delivered) {
            return vec![];
        }
        if self.inbound.get(&first).is_some_and(|a| a.count != f.count) {
            return vec![];
        }
        if !budget.reserve(1, f.bytes.len()) {
            return vec![];
        }
        let assembly = self.inbound.entry(first).or_insert_with(|| Assembly {
            count: f.count,
            parts: BTreeMap::new(),
            updated: now,
        });
        assembly.updated = now;
        assembly.parts.insert(f.index, f.bytes);
        ack.accept(f.seq);
        if !ordered && assembly.complete() {
            return vec![self.inbound.remove(&first).unwrap().assemble(budget)];
        }
        if !ordered {
            return vec![];
        }
        self.deliver(budget)
    }

    // 同一方向只有一个活动请求。已取消的分片范围总在下一次请求之前。
    fn discard_through(&mut self, seq: u64, budget: &mut Budget) {
        self.delivered = self.delivered.max(seq);
        while self
            .inbound
            .first_key_value()
            .is_some_and(|(&first, _)| first <= seq)
        {
            let (_, assembly) = self.inbound.pop_first().unwrap();
            for part in assembly.parts.into_values() {
                budget.remove(part.len());
            }
        }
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
        channel: Channel,
        ack: ReplayWindow,
        now: Instant,
        congestion: &mut Congestion,
        budget: &mut Budget,
    ) {
        if ack.highest == 0 {
            return;
        }
        let bulk = channel.bulk();
        self.outbound.retain_mut(|item| {
            let Some(sent) = item.sent else {
                return true;
            };
            if !item.acknowledge(ack, bulk) {
                return true;
            }
            budget.remove(item.data.bytes.len());
            let sample = (item.attempt != Attempt::Retried).then_some(now - sent);
            if bulk && let Some(rtt) = sample {
                congestion.observe_bulk(now, rtt);
            }
            congestion.acked(item.data.bytes.len(), sample, bulk);
            false
        });
    }

    fn send_window(&self, channel: Channel) -> impl Iterator<Item = &Outgoing> {
        let oldest = self.outbound.front().map_or(1, |p| p.data.seq);
        // 同一槽下次使用时，上一组必须已全部确认。最早一组即使只剩一片也要保留。
        let width = if channel == Channel::FileData {
            MAX_IN_FLIGHT as u64 - (oldest - 1) % 64
        } else {
            64
        };
        self.outbound
            .iter()
            .take_while(move |p| p.data.seq - oldest < width)
    }

    fn next(
        &mut self,
        channel: Channel,
        now: Instant,
        congestion: &mut Congestion,
        bulk_window: usize,
    ) -> Option<(bool, Vec<u8>)> {
        let limit = channel.bulk().then_some(bulk_window);
        let index = self.send_window(channel).position(|p| {
            congestion
                .send_at(p, now, limit)
                .is_some_and(|at| at <= now)
        });
        let part = index.map(|i| &mut self.outbound[i]);
        if part.is_none() && self.receipts.due.is_none_or(|due| due > now) {
            return None;
        }
        let ack = self.receipts.take(now);
        let data = part.map(|p| {
            congestion.sent(p, now, channel.bulk());
            &p.data
        });
        // 纯确认可以直接走控制队列，双向传输时不用等本机的正文发完。
        let low = channel.bulk() && data.is_some();
        Some((low, Frame::encode(channel, ack, data)))
    }
}

struct Congestion {
    bulk_sample: Option<(Instant, Duration)>, // 每轮保留最快的低优先级分片确认，减少单包抖动对出口调速的影响。
    bulk_inflight: usize,
    control_inflight: usize,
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
            bulk_sample: None,
            bulk_inflight: 0,
            control_inflight: 0,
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
    fn observe_bulk(&mut self, now: Instant, rtt: Duration) {
        if self
            .bulk_sample
            .is_none_or(|(at, last)| rtt <= last || now - at > PROBE_GRACE)
        {
            self.bulk_sample = Some((now, rtt));
        }
    }

    fn send_at(&self, item: &Outgoing, now: Instant, limit: Option<usize>) -> Option<Instant> {
        if limit == Some(0) {
            return None;
        }
        let window = self.window.min(limit.unwrap_or(usize::MAX));
        let mut available = window.saturating_sub(self.bulk_inflight);
        if limit.is_none() {
            // 文件占满窗口或超时缩窗时，控制通道仍共用一个分片的额度，避免暂停期间卡住取消和静音。
            available = available.max(MSS);
        }
        match item.sent {
            Some(sent) if limit.is_none() => Some(sent + self.rto.max(Duration::from_millis(100))),
            Some(sent) => Some(sent + self.rto),
            None if self.control_inflight + item.data.bytes.len() <= available => Some(now),
            None => None,
        }
    }

    fn sent(&mut self, item: &mut Outgoing, now: Instant, bulk: bool) {
        if let Some(sent) = item.sent.replace(now) {
            if self.last_loss.is_none_or(|loss| sent > loss) {
                self.back_off(item);
                self.last_loss = Some(now);
            }
            item.attempt = Attempt::Retried;
        } else if bulk {
            self.bulk_inflight += item.data.bytes.len();
        } else {
            self.control_inflight += item.data.bytes.len();
        }
    }

    fn long_path(&self) -> bool {
        self.mean
            .is_some_and(|rtt| rtt >= Duration::from_millis(50))
    }

    fn back_off(&mut self, item: &Outgoing) {
        // 长路径上，后续分片已经抵达说明传输仍有进展。只减一次窗口，不提前补发。
        // 没有后续确认，或同一片再次超时时，仍按整条路径可能停滞处理。
        if item.attempt == Attempt::LaterAcked && self.long_path() {
            self.threshold = (self.window * 3 / 4).max(2 * MSS);
            self.window = self.threshold;
        } else {
            self.threshold = (self.window / 2).max(2 * MSS);
            self.window = 2 * MSS;
            self.rto = (self.rto * 2).min(Duration::from_secs(5));
        }
    }

    fn acked(&mut self, size: usize, sample: Option<Duration>, bulk: bool) {
        if bulk {
            self.bulk_inflight -= size;
        } else {
            self.control_inflight -= size;
        }
        let step = if self.window < self.threshold {
            size
        } else {
            // 长路径每秒只有几轮反馈。加快恢复在途额度，实际发包仍受本机出口节奏约束。
            let growth = if bulk && self.long_path() {
                2 * MSS
            } else {
                MSS
            };
            (growth * size / self.window).max(1)
        };
        self.window = (self.window + step).min(MAX_IN_FLIGHT * MSS);
        let Some(sample) = sample else {
            return;
        };
        self.deviation = match self.mean {
            Some(mean) => (3 * self.deviation + mean.abs_diff(sample)) / 4,
            None => sample / 2,
        };
        let mean = self.mean.map_or(sample, |prev| (7 * prev + sample) / 8);
        self.mean = Some(mean);
        // 稳定链路的偏差趋近零，仍要给分批发送和对端合并确认留出时间。
        let margin = (4 * self.deviation).max(Duration::from_millis(25));
        self.rto = (mean + margin).clamp(Duration::from_millis(35), Duration::from_secs(5));
    }
}

#[derive(Default)]
pub(super) struct Reliable {
    flows: [Flow; CHANNELS.len()],
    latest: [Option<Bytes>; 4],
    queued: Budget,
    buffered: Budget,
    congestion: Congestion,
    cursor: usize,
    receiving: Option<TransferId>, // 当前向该来源请求的正文或清单。
    file_acked: Option<Instant>,   // 最近一次有正文分片得到新确认。
}

impl Reliable {
    pub fn expect_file(&mut self, id: TransferId) {
        self.receiving = Some(id);
    }

    pub fn file_progress(&self, outgoing: bool) -> Option<Instant> {
        if outgoing {
            return self.file_acked;
        }
        // 取消后可能还有整块旧数据在路上。首片带有请求标识，确认归属后才允许延长本轮等待。
        self.flows[Channel::FileData as usize - 1]
            .inbound
            .values()
            .filter(|a| a.parts.contains_key(&0))
            .map(|a| a.updated)
            .max()
    }

    pub fn bulk_backlog(&self) -> bool {
        // 零星分片尚未确认时，不因单个探测丢失就判定整个出口拥塞。
        self.congestion.bulk_inflight >= 2 * MSS
    }

    pub fn take_bulk_rtt(&mut self, now: Instant) -> Option<Duration> {
        let (at, sample) = self.congestion.bulk_sample.take()?;
        (now - at <= PROBE_GRACE).then_some(sample)
    }

    // 每个方向同时只传一个文件。文件结束时释放该方向的剩余分片。
    pub fn discard_file(&mut self, outgoing: bool) {
        let data = &mut self.flows[Channel::FileData as usize - 1];
        if outgoing {
            self.file_acked = None;
            for item in data.outbound.drain(..) {
                self.queued.remove(item.data.bytes.len());
                if item.sent.is_some() {
                    self.congestion.bulk_inflight -= item.data.bytes.len();
                }
            }
        } else {
            self.receiving = None;
            if let Some((&first, last)) = data.inbound.last_key_value() {
                data.discard_through(first + u64::from(last.count - 1), &mut self.buffered);
            }
        }
    }

    // 首次成员快照小于 MSS，固定是成员通道的第一片。后续静音、昵称更新不阻塞建连。
    pub fn introduction_acked(&self) -> bool {
        let flow = &self.flows[Channel::Member as usize - 1];
        flow.last_sent != 0 && flow.outbound.front().is_none_or(|part| part.data.seq != 1)
    }

    pub fn is_member_frame(body: &[u8]) -> bool {
        body.starts_with(&(Channel::Member as u16).to_be_bytes())
    }

    pub fn queue(&mut self, channel: Channel, bytes: Bytes) -> bool {
        let index = channel as usize - 1;
        if channel.state() && self.pending(channel) {
            // 已编号的分片必须发送。还没编号的全量状态只保留最新一份。
            self.latest[index] = Some(bytes);
            return true;
        }
        self.flows[index].queue(bytes, &mut self.queued, MSS)
    }

    pub fn queue_bulk(&mut self, channel: Channel, bytes: Bytes, payload: usize) -> bool {
        debug_assert!(channel.bulk());
        // 最大的聊天图片仍须在协议允许的分片数内发完。
        let payload = payload.max(bytes.len().div_ceil(MAX_FRAGMENTS)).min(MSS);
        self.flows[channel as usize - 1].queue(bytes, &mut self.queued, payload)
    }

    pub fn pending(&self, channel: Channel) -> bool {
        !self.flows[channel as usize - 1].outbound.is_empty()
    }

    pub fn busy(&self) -> bool {
        self.queued.parts > 0 || self.flows.iter().any(|f| f.receipts.due.is_some())
    }

    pub fn next_send(&self, now: Instant, bulk_window: usize) -> Option<Instant> {
        let acks = self.flows.iter().filter_map(|flow| flow.receipts.due);
        self.flows
            .iter()
            .zip(CHANNELS)
            .flat_map(|(flow, channel)| {
                flow.send_window(channel).filter_map(move |part| {
                    self.congestion
                        .send_at(part, now, channel.bulk().then_some(bulk_window))
                })
            })
            .chain(acks)
            .min()
    }

    pub fn poll(&mut self, now: Instant, bulk_window: usize) -> Option<(bool, Vec<u8>)> {
        for offset in 0..CHANNELS.len() {
            let index = (self.cursor + offset) % CHANNELS.len();
            let channel = CHANNELS[index];
            if let Some(packet) =
                self.flows[index].next(channel, now, &mut self.congestion, bulk_window)
            {
                self.cursor = (index + 1) % CHANNELS.len();
                return Some(packet);
            }
        }
        None
    }

    pub fn receive(
        &mut self,
        bytes: Bytes,
        now: Instant,
        base_rtt: Duration,
    ) -> Option<(Channel, Vec<Bytes>)> {
        let frame = Frame::decode(bytes)?;
        let index = frame.channel as usize - 1;
        let flow = &mut self.flows[index];
        let pending = flow.outbound.len();
        flow.acknowledge(
            frame.channel,
            frame.ack,
            now,
            &mut self.congestion,
            &mut self.queued,
        );
        if frame.channel == Channel::FileData && flow.outbound.len() < pending {
            self.file_acked = Some(now);
        }
        if frame.channel.state()
            && flow.outbound.is_empty()
            && let Some(latest) = self.latest[index].take()
        {
            flow.queue(latest, &mut self.queued, MSS);
        }
        let part = frame.data?;
        // 首次声明可能同时确认本机声明。先回确认，让对端能接收紧接着发送的业务消息。
        if frame.channel == Channel::Member && part.seq == 1 {
            self.cursor = index;
        }
        let messages = self.accept_data(frame.channel, part, now, base_rtt);
        Some((frame.channel, messages))
    }

    fn accept_data(
        &mut self,
        channel: Channel,
        part: Fragment,
        now: Instant,
        base_rtt: Duration,
    ) -> Vec<Bytes> {
        let flow = &mut self.flows[channel as usize - 1];
        if channel == Channel::FileData
            && (part.seq <= flow.delivered || !part.accepts_file(self.receiving))
        {
            // 取消时在途的正文仍要确认，避免重传。没有接收任务就不再组装。
            let last = part.seq + u64::from(part.count - part.index - 1);
            flow.discard_through(last, &mut self.buffered);
            flow.receipts
                .schedule(channel, part.seq, now)
                .accept(part.seq);
            return vec![];
        }
        // 连续文件分片每两片确认一次。块末尾立即确认，短路径也不必等满 5 ms。
        let due =
            if channel == Channel::FileData && part.seq % 2 == 1 && part.index + 1 < part.count {
                now + (base_rtt / 8).min(Duration::from_millis(5))
            } else {
                now
            };
        flow.receive(part, channel, &mut self.buffered, now, due)
    }
}

#[test]
fn canceled_and_duplicate_file_fragments_do_not_keep_a_download_alive() {
    let now = Instant::now();
    let old = TransferId([1; 16]);
    let next = TransferId([2; 16]);
    let packet = |id: TransferId, first: u64, index: u16| {
        let part = Fragment {
            seq: first + u64::from(index),
            index,
            count: 3,
            bytes: Bytes::copy_from_slice(&id.0),
        };
        Bytes::from(Frame::encode(
            Channel::FileData,
            ReplayWindow::default(),
            Some(&part),
        ))
    };
    let mut rx = Reliable::default();
    rx.expect_file(old);
    rx.receive(packet(old, 1, 0), now, Duration::ZERO);
    rx.receive(
        packet(old, 1, 0),
        now + Duration::from_secs(20),
        Duration::ZERO,
    );
    assert_eq!(rx.file_progress(false), Some(now));

    rx.discard_file(false);
    rx.expect_file(next);
    rx.receive(
        packet(old, 1, 1),
        now + Duration::from_secs(21),
        Duration::ZERO,
    );
    assert_eq!(rx.buffered.parts, 0);
    let (_, ack) = rx.poll(now + Duration::from_secs(21), 0).unwrap();
    assert_eq!(Frame::decode(ack.into()).unwrap().ack.highest, 2);
    assert_eq!(rx.file_progress(false), None);

    // 尚未见过的旧块乱序抵达，不能为新下载续期。
    let start = now + Duration::from_secs(22);
    rx.receive(packet(next, 7, 0), start, Duration::ZERO);
    rx.receive(
        packet(old, 4, 1),
        start + Duration::from_secs(1),
        Duration::ZERO,
    );
    rx.receive(
        packet(old, 4, 0),
        start + Duration::from_secs(2),
        Duration::ZERO,
    );
    assert_eq!(rx.file_progress(false), Some(start));
    assert_eq!(rx.buffered.parts, 1);
    rx.discard_file(false);
    assert_eq!(rx.buffered.bytes, 0);
}

#[test]
fn a_full_file_window_still_allows_control_during_a_pause() {
    let now = Instant::now();
    let mut tx = Reliable::default();
    let data = Bytes::from(vec![1; tx.congestion.window]);
    assert!(tx.queue_bulk(Channel::FileData, data, MSS));
    while tx.poll(now, usize::MAX).is_some() {}

    // 旧分片还没获得确认，出口已暂停发送文件。静音状态仍须立即发出。
    assert!(tx.queue(Channel::Member, Bytes::from_static(&[1])));
    assert_eq!(tx.next_send(now, 0), Some(now));
    let (low, packet) = tx.poll(now, 0).unwrap();
    assert!(!low && Reliable::is_member_frame(&packet));
    assert!(tx.poll(now, 0).is_none());
}

#[test]
fn a_lost_file_ack_does_not_let_later_groups_overwrite_it() {
    let now = Instant::now();
    let ms = Duration::from_millis;
    let mut tx = Reliable::default();
    let mut rx = Reliable::default();
    let body = Bytes::from(vec![1; (MAX_IN_FLIGHT + 1) * 16]);
    rx.expect_file(TransferId([1; 16]));
    assert!(tx.queue_bulk(Channel::FileData, body.clone(), 16));
    for seq in 1..=MAX_IN_FLIGHT {
        let (_, data) = tx.poll(now, usize::MAX).unwrap();
        rx.receive(data.into(), now, ms(70));
        if seq == 1 {
            assert_eq!(rx.next_send(now, 0), Some(now + ms(5)));
        }
        if let Some((_, ack)) = rx.poll(now, 0)
            && seq != 64
        {
            tx.receive(ack.into(), now, ms(70));
        }
    }
    // 第一组最后一次确认丢失。即使后面各组都已确认，也不能复用它的槽位。
    assert!(tx.poll(now, usize::MAX).is_none());
    let retry = now + ms(500);
    let (_, data) = tx.poll(retry, usize::MAX).unwrap();
    rx.receive(data.into(), retry, ms(70));
    let (_, ack) = rx.poll(retry + ms(5), 0).unwrap();
    tx.receive(ack.into(), retry + ms(5), ms(70));
    let (_, last) = tx.poll(retry + ms(5), usize::MAX).unwrap();
    let (_, messages) = rx.receive(last.into(), retry + ms(5), ms(70)).unwrap();
    assert_eq!(messages, [body]);
}
