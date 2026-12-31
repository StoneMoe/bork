#[cfg(test)]
mod calls;

#[cfg(windows)]
use crate::screen::{Feedback, Observation};
use bork_core::{
    protocol::MAX_DATAGRAM,
    room::{Delivery, Room, UploadProbe},
};
use bytes::Bytes;
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;

// 只在实际发送时展开目标，队列容量按分片数计算。整张画面共享同一份地址列表。
enum Destination {
    One(SocketAddr),
    Video(Arc<[SocketAddr]>, usize),
}

struct Datagram {
    to: Destination,
    packet: Bytes,
    delivery: Delivery,
}

impl Datagram {
    fn address(&self, ipv6: bool) -> SocketAddr {
        let mut to = match &self.to {
            Destination::One(addr) => *addr,
            Destination::Video(targets, n) => targets[*n],
        };
        if ipv6 && let IpAddr::V4(ip) = to.ip() {
            to.set_ip(ip.to_ipv6_mapped().into());
        }
        to
    }

    fn advance(&mut self) -> bool {
        if let Destination::Video(targets, n) = &mut self.to {
            *n += 1;
            return *n < targets.len();
        }
        false
    }

    fn remaining(&self) -> u64 {
        match &self.to {
            Destination::One(_) => 1,
            Destination::Video(targets, n) => (targets.len() - n) as u64,
        }
    }

    fn expired(&self, now: Instant) -> bool {
        match self.delivery {
            Delivery::Voice(end)
            | Delivery::Microphone(end)
            | Delivery::SystemAudio(end)
            | Delivery::Video(end)
            | Delivery::VideoParity(end) => now >= end,
            _ => false,
        }
    }
}

// 限制连续写入内核的时间跨度。多次 flush 或套接字持续可写都不会提前补满额度。
const BURST: Duration = Duration::from_millis(4);
const CALL_BURST: Duration = Duration::from_millis(1);
const ONE_PACKET_RATE: usize = MAX_DATAGRAM * 1000 / BURST.as_millis() as usize;
const BULK_BATCH: Duration = Duration::from_millis(16);
const RECENT: Duration = Duration::from_millis(120);
const VIDEO_BACKLOG: Duration = Duration::from_millis(150);

const BULK_RATE: usize = 32_000_000; // 每秒字节数。限制高速链路上所有文件共用的出口。
const VIDEO_RATE: usize = 525_000; // 每份最多 4.2 Mbps，含包头，允许短时追赶 3.2 Mbps 的编码输出。

#[derive(Clone, Copy)]
struct UploadTarget {
    at: Instant,
    addr: SocketAddr,
    bulk: bool,
}

#[derive(Default)]
struct Upload {
    next_probe: Option<Instant>,
    due: Option<Instant>, // 视频与后台传输共享一个时钟，窄带时避免两路同时抢发大包。
    video_bytes: usize,   // 上一次发低优先级分片后，已发送的视频字节数。
    recent: Option<UploadTarget>,
    fast_start: bool, // 初始或长停顿刚恢复时，允许比正常通话更快地加速。
    last_audio: Option<Instant>,
    last_delay: Duration,
    file_sent: Option<(Instant, usize)>, // 通话期间，自上次探测起实际发出的后台数据。
    file_backoff: Option<Instant>,       // 最近一次为语音收紧文件发送的时间。
    saturated_since: Option<Instant>,    // 后台发送降到最低速后仍明显排队的起点。
    #[cfg(windows)]
    lost_video: Option<[u8; 16]>, // 最近因本机分片过期而需要新关键帧的流。
    rate: usize,                         // 每秒字节数，按出口计入每一份转发。
}

impl Upload {
    const LOW_RATE: usize = 48_000; // 以这个速率送完一个满分片约需 25 ms。
    const SLOW_PROBE_RATE: usize = 16_000;
    const FILE_START_LIMIT: usize = 120_000; // 较长路径上文件结束快速起步的速率，单位为字节每秒。
    const DRAIN: Duration = Duration::from_millis(800);
    const RECOVERY_RATE: usize = 52_000; // 反复拥塞时为语音留出余量，避免文件反复探到刚才的峰值。
    const MIN_RATE: usize = 6_000;
    const MIN_FILE_RATE: usize = 1_500; // 通话时正文可以更慢，给极窄上行留出语音带宽。

    fn audio_active(&self, now: Instant) -> bool {
        self.last_audio
            .is_some_and(|last| now.saturating_duration_since(last) <= RECENT)
    }

    // 起步时的小分片可能跨过一次系统唤醒。普通额度还不够发一个满包时，
    // 允许小分片用完这段额度。高速时限制突发，避免语音排在一批文件之后。
    fn call_burst(&self) -> Duration {
        if self.rate < ONE_PACKET_RATE {
            BURST
        } else {
            CALL_BURST
        }
    }

    fn sending_video(&self) -> bool {
        self.recent.is_some_and(|target| !target.bulk)
    }

    fn sample_bulk(&mut self, room: &mut Room, now: Instant, addr: SocketAddr) -> bool {
        if self.rate == 0 {
            return false;
        }
        let Some((base, extra)) = room.take_bulk_delay(now, addr) else {
            return false;
        };
        // 计时从交给宿主开始。低速时一个满包需等待平均半个包的余量，再串行发完自身。
        let packet = Duration::from_millis((MAX_DATAGRAM * 1500 / self.rate) as u64);
        self.sample(
            now,
            extra.saturating_sub(packet.max(BULK_BATCH)),
            BULK_RATE,
            true,
        );
        // 一个往返内可以收到多批确认。等本轮提速的结果传回来，再做下一次调整。
        self.next_probe = self.next_probe.max(Some(now + base));
        true
    }

    fn pause_bulk(&mut self, now: Instant) {
        // 同一次探测还没收到回复，给语音让路。重测前的唤醒不能提前补发后台数据。
        let retry = now + Duration::from_millis(12);
        self.next_probe = Some(retry);
        self.due = Some(self.due.unwrap_or(now).max(retry + BURST));
    }

    fn back_off_file(&mut self, now: Instant, delay: Duration, short: bool) {
        // 短路径已有更早的渐进减速，通常几次探测就能消化突发。只有较深的排队才需要停发。
        let threshold = if short { 38 } else { 21 };
        if delay < Duration::from_millis(threshold)
            || self.file_backoff.is_some_and(|at| now - at < Self::DRAIN)
        {
            return;
        }
        self.file_backoff = Some(now);
        self.fast_start = true;
        self.rate = (self.rate / 4).clamp(Self::MIN_FILE_RATE, Self::SLOW_PROBE_RATE);
    }

    fn sample_call_file(&mut self, now: Instant, delay: Duration, base: Duration) {
        if self.idle(now) {
            self.rate = Self::SLOW_PROBE_RATE;
            self.fast_start = true;
        }
        let busy = self.file_demand(now);
        // 探测延迟刚升高时略降权重，连续升高时按实际排队时间退让。
        let pressure = delay.min(self.last_delay).max(delay * 3 / 4);
        let short = base <= UploadProbe::SHORT_RTT;
        self.back_off_file(now, pressure, short);
        let age = self.file_backoff.map(|at| now - at);
        if age.is_none_or(|d| d >= Duration::from_millis(220)) {
            self.adjust_call_file(pressure, delay, busy, short);
        }
        // 先让已交给系统的数据排空，再小步恢复。反复骤降时避免每次都从头探测峰值。
        // 短路径能更快察觉再次排队，过长的低速限制会浪费带宽恢复后的空档。
        let ceiling = self.file_ceiling(age, short);
        self.rate = self.rate.clamp(Self::MIN_FILE_RATE, ceiling);
        self.last_delay = delay;
        self.saturated_since = None;
        self.schedule_probe(now);
        if self.rate < 180_000 {
            let interval = (base / 2).min(Duration::from_millis(80));
            self.next_probe = self.next_probe.max(Some(now + interval));
        }
    }

    fn file_ceiling(&self, age: Option<Duration>, short: bool) -> usize {
        let Some(age) = age else { return BULK_RATE };
        let (probe, recovery) = if short {
            (Duration::from_millis(500), Duration::from_millis(2300))
        } else {
            (Self::DRAIN, Duration::from_secs(10))
        };
        if age < probe {
            return Self::SLOW_PROBE_RATE;
        }
        if age >= recovery {
            return BULK_RATE;
        }
        // 长路径要多等几轮反馈。只有快速起步期间没再出现明显排队，才略微放宽上限。
        // 反复试探同一个过高的速率，反而会拖慢稳定窄带的交付。
        if !short && self.fast_start {
            64_000
        } else {
            Self::RECOVERY_RATE
        }
    }

    fn file_demand(&mut self, now: Instant) -> bool {
        // 低速也看实际发送量。多名接收者等同一来源时，空队列提速会在下一批数据到来时抢占语音。
        let Some((start, bytes)) = self.file_sent.replace((now, 0)) else {
            return true;
        };
        let budget = (now - start).as_micros() * self.rate as u128;
        bytes as u128 * 1_000_000 >= budget * 3 / 5
    }

    fn adjust_call_file(&mut self, pressure: Duration, delay: Duration, busy: bool, short: bool) {
        // 窄带下一个在发的包就能占用几毫秒。提速后更早收紧，免得较长的路径来不及退让。
        let (cut, clear) = match (short, self.rate) {
            (true, ..=64_000) => (11, 4),
            (true, _) => (5, 4),
            (false, ..Self::FILE_START_LIMIT) => (11, 5),
            (false, _) => (7, 1),
        };
        if delay.as_millis() >= cut {
            self.fast_start = false;
            self.trim_file_rate(pressure, delay, cut);
        } else if busy && pressure.as_millis() <= clear {
            self.raise_file_rate(short);
        }
    }

    fn trim_file_rate(&mut self, pressure: Duration, delay: Duration, cut: u128) {
        if pressure.as_millis() < cut {
            if self.rate >= Self::LOW_RATE {
                self.rate -= self.rate / 8;
            }
        } else if pressure.as_millis() > 35 {
            self.rate /= 2;
        } else if delay >= self.last_delay {
            self.rate -= self.rate / 5;
        }
    }

    fn raise_file_rate(&mut self, short: bool) {
        // 低速时探测稀疏，及时恢复。短路径可以更快走完初始加速。
        let divisor = match (short, self.rate) {
            (_, ..Self::SLOW_PROBE_RATE) => 4,
            (_, ..Self::LOW_RATE) => 5,
            (true, _) if self.fast_start => 11,
            (true, 130_000..) => 18,
            (false, ..Self::FILE_START_LIMIT) if self.fast_start => 13,
            // 长路径在收到下一轮反馈前能多次提速。高速时继续小步增加，
            // 避免短时冲过出口容量，又长时间退回低速。
            (false, Self::FILE_START_LIMIT..) => 60,
            _ => 38,
        };
        self.rate += self.rate / divisor;
    }

    fn idle(&self, now: Instant) -> bool {
        self.next_probe
            .is_none_or(|at| now.saturating_duration_since(at) > Duration::from_secs(2))
    }

    fn sample(&mut self, now: Instant, extra: Duration, ceiling: usize, busy: bool) {
        if self.idle(now) {
            // 初次发送还不清楚上行容量。先留出同时发送麦克风和立体声的余量。
            self.rate = Self::LOW_RATE;
            self.fast_start = true;
        } else {
            self.adjust(extra, busy, self.audio_active(now));
        }
        self.file_sent = None;
        self.last_delay = extra;
        self.rate = self.rate.clamp(Self::MIN_RATE, ceiling);
        // 只看超过正常往返时间的部分。稳定的长路径不代表本机出口已满。
        if busy && self.rate == Self::MIN_RATE && extra >= Duration::from_millis(40) {
            self.saturated_since.get_or_insert(now);
        } else {
            self.saturated_since = None;
        }
        self.schedule_probe(now);
    }

    fn schedule_probe(&mut self, now: Instant) {
        // 低速时减少探测本身的流量。沿用计划时刻，避免在 10/20 ms 批次的相同位置反复采样。
        let period = Duration::from_millis(match self.rate {
            r if r < Self::MIN_RATE => 270,
            0..=Self::SLOW_PROBE_RATE if self.file_sent.is_some() => 87,
            0..=Self::SLOW_PROBE_RATE => 107,
            rate if self.fast_start || rate >= 200_000 => 17,
            rate if rate < Self::LOW_RATE => 47,
            0..140_000 if self.file_sent.is_some() => 20,
            _ => 33,
        });
        let scheduled = self.next_probe.unwrap_or(now) + period;
        self.next_probe = Some(if scheduled <= now {
            now + period
        } else {
            scheduled
        });
    }

    fn adjust(&mut self, extra: Duration, busy: bool, audio: bool) {
        // 成批交付也会出现十几毫秒等待。等待增长时退让，已经在回落时避免反复减速。
        let ms = extra.as_millis();
        let previous = self.last_delay.as_millis();
        // 讲话时，达到 1.6 Mbps 就结束快速提速。
        // 否则首张关键帧还在传输，出口速率可能在一次往返内超过上行容量。
        if audio && self.rate >= 200_000 {
            self.fast_start = false;
        }
        // 窗口切换结束后，空队列也测到过零星的 20～30 ms 抖动。
        // 此时不因孤立样本降速。连续排队或明显的长等待仍需退让。
        if !audio && !busy && previous <= 20 && ms <= 35 {
            return;
        }
        if ms > 20 {
            self.back_off(ms, previous);
        } else if self.delay_growing(ms, previous, audio) {
            // 起步时从空队列突然转为排队，先撤回最近一次提速。
            // 已在周期性成批交付的链路上，小步退让即可。
            let divisor = match (self.fast_start, previous) {
                (true, 0..=2) => 5,
                _ if ms >= 14 => 8,
                _ => 16,
            };
            self.rate -= self.rate / divisor;
        } else if busy {
            self.increase(ms, previous, audio);
        }
    }

    fn delay_growing(&self, ms: u128, previous: u128, audio: bool) -> bool {
        // 在 500 kbps 链路上，单个 1200 字节的分片就要近 20 ms 才能发完。
        // 低速时保留一包的余量。
        // 画面经常成批到达。中等幅度的抖动连续出现并且仍在增长时才压低视频速率。
        let delayed = match (self.sending_video(), audio) {
            (true, _) => previous >= 12,
            (false, true) => ms >= 8,
            _ => ms >= 12,
        };
        self.rate >= Self::LOW_RATE && delayed && ms > previous + 1
    }

    fn increase(&mut self, ms: u128, previous: u128, audio: bool) {
        // 成批交付时，探测包可能连续落在相同位置。起步允许小步试探平稳的延迟，
        // 连续两次都几乎没有排队才大步加速，避免刚退让就再次把队列填满。
        // 极低速时两次测量相隔更久。队列已排空时及时恢复，不让音视频在本机继续积压。
        let slow = self.rate <= Self::SLOW_PROBE_RATE;
        // 文件可以停等。视频若因零星抖动长时间低于编码速率，已采集的画面会在本机过期。
        let hold = if self.sending_video() { 10 } else { 5 };
        if audio && ms >= hold && !self.fast_start {
            return;
        }
        let can_probe = if self.fast_start {
            ms <= previous
        } else {
            ms <= 12 && ms < previous
        };
        if ms > 6 && !can_probe {
            return;
        }
        let divisor = match (self.fast_start || slow, ms.max(previous)) {
            (false, _) if self.rate >= Self::LOW_RATE => 40,
            (false, _) => 20,
            (true, 0) => 5,
            (true, 1..=2) => 7,
            _ => 10,
        };
        self.rate += self.rate / divisor;
    }

    fn back_off(&mut self, ms: u128, previous: u128) {
        // 一次排队会影响连续几个探测。延迟仍增长时快速退让，回落时避免连续减半，
        // 否则短时间内连已经编码好的关键帧也送不完。
        if ms > 35 {
            self.fast_start = true;
            if previous <= 35 || ms > previous + 1 || (ms > 80 && ms >= previous) {
                self.rate /= if ms > 80 { 4 } else { 2 };
            } else if ms >= previous {
                self.rate -= self.rate / 8;
            }
        } else if self.rate <= Self::LOW_RATE {
            // 一个满分片就可能占用 25 ms，不能让单包串行发送触发连续减速。
            self.fast_start = true;
        } else if previous <= 20 {
            self.fast_start = false;
            self.rate = self.rate * 2 / 3;
        } else if ms > previous + 1 {
            self.rate -= self.rate / 8;
        }
    }

    fn charge(&mut self, d: &Datagram, now: Instant) {
        let bytes = d.packet.len() + 48; // 计入 IPv6 和 UDP 头。
        let ceiling = match &d.to {
            Destination::Video(targets, _) => {
                self.video_bytes = self.video_bytes.saturating_add(bytes);
                VIDEO_RATE * targets.len()
            }
            _ if matches!(
                d.delivery,
                Delivery::Voice(_) | Delivery::Microphone(_) | Delivery::SystemAudio(_)
            ) =>
            {
                // 恢复讲话时，后台传输可能已占满上行。先给一路语音让出带宽，不用等一轮探测。
                if self.rate > 0 && !self.audio_active(now) && self.recent.is_some_and(|t| t.bulk) {
                    self.rate = self
                        .rate
                        .saturating_sub(bytes * 1000 / bork_media::FRAME_MS)
                        .max(Self::MIN_FILE_RATE);
                }
                // 发出语音时减少后台积攒的突发额度，给下一个 10 ms 语音帧留空隙。
                self.due = self.due.map(|due| due.max(now - BURST / 2));
                self.last_audio = Some(now);
                return;
            }
            _ if matches!(d.delivery, Delivery::Low | Delivery::Prediction) => {
                self.video_bytes = 0;
                // 预测包也消耗出口时间，但不能当作文件用满了发送额度。
                if matches!(d.delivery, Delivery::Low)
                    && let Some((_, sent)) = &mut self.file_sent
                {
                    *sent += bytes;
                }
                BULK_RATE
            }
            _ => return,
        };
        let rate = if self.next_probe.is_some() {
            self.rate.min(ceiling)
        } else if self.audio_active(now) && matches!(d.delivery, Delivery::Low) {
            Self::SLOW_PROBE_RATE
        } else {
            ceiling
        };
        let elapsed = Duration::from_nanos(bytes as u64 * 1_000_000_000 / rate as u64);
        // Windows 计时器可能晚约 15 ms 才唤醒。只补回排队期间实际经过的时间，限制长停顿后的突发。
        let catch_up = if self.audio_active(now) && matches!(d.delivery, Delivery::Low) {
            self.call_burst()
        } else {
            Duration::from_millis(12)
        };
        let start = self.due.unwrap_or(now).max(now - catch_up);
        self.due = Some(start + elapsed);
    }
}

const VOICE: usize = 0;
const SYSTEM_AUDIO: usize = 1;
const CONTROL: usize = 2;
const VIDEO: usize = 3;
const BULK: usize = 4;

#[derive(Default)]
struct Queue {
    packets: VecDeque<Datagram>,
    expired: u64,
}

pub(crate) struct Endpoint {
    #[cfg(test)]
    captured: Option<Vec<(usize, SocketAddr, Bytes)>>, // 弱网模拟在 UDP 出口接管已经调度的包。
    pub socket: UdpSocket,
    pub addr: SocketAddr,
    queues: [Queue; 5],
    upload: Upload,
    pub dropped: u64,
    pub predictions: u64,
}

impl Endpoint {
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        let domain = Domain::for_address(addr);
        let socket = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
        if addr.is_ipv6() {
            socket.set_only_v6(!addr.ip().is_unspecified())?;
        }
        socket.set_nonblocking(true)?;
        let _ = socket.set_recv_buffer_size(4 << 20);
        let _ = socket.set_send_buffer_size(2 << 20);
        socket.bind(&addr.into())?;
        let socket = UdpSocket::from_std(socket.into())?;
        let addr = socket.local_addr()?;
        Ok(Self {
            #[cfg(test)]
            captured: None,
            socket,
            addr,
            queues: Default::default(),
            upload: Upload::default(),
            dropped: 0,
            predictions: 0,
        })
    }

    pub fn pending(&self) -> bool {
        self.queues.iter().any(|q| !q.packets.is_empty())
    }

    pub fn audio_active(&self) -> bool {
        self.upload.audio_active(crate::now())
    }

    pub fn bulk_constrained(&self) -> bool {
        let upload = &self.upload;
        let now = crate::now();
        // 极低速时一个文件包的发送间隔就可能超过 RECENT。下一片还得等时，维持受限判断。
        upload.rate <= Upload::MIN_RATE
            && upload.file_sent.is_some()
            && upload.recent.is_some_and(|target| {
                target.bulk && (now - target.at <= RECENT || self.paced_until(now).is_some())
            })
    }

    pub fn prepare_bulk(&self, room: &mut Room) -> Instant {
        let now = crate::now();
        // 低速时让分片尽量留在可靠层，避免等待本机发送时钟的时间计入确认时延。
        let pause = if self.upload.audio_active(now)
            && self.queues[VIDEO].packets.is_empty()
            && (1..=Upload::LOW_RATE).contains(&self.upload.rate)
        {
            self.paced_until(now)
        } else {
            self.file_pause_until(now)
        };
        if let Some(until) = pause {
            room.pause_bulk();
            return room.next_deadline().min(until);
        }
        // Windows 的定时器可能隔 16 ms 才唤醒。通话时音频事件也会唤醒发送线程，缩短排队。
        let audio = self.upload.audio_active(now);
        let batch = if audio {
            Duration::from_millis(10)
        } else {
            BULK_BATCH
        };
        let share = if self.queues[VIDEO].packets.is_empty() {
            1
        } else {
            4
        };
        room.set_bulk_budget(
            self.upload.rate.min(BULK_RATE) / share,
            self.queues[BULK].packets.len(),
            batch,
            audio,
        );
        room.next_deadline()
    }

    pub fn expired_media(&self) -> (u64, u64) {
        (
            self.queues[VOICE].expired + self.queues[SYSTEM_AUDIO].expired,
            self.queues[VIDEO].expired,
        )
    }

    pub fn probe_upload(&mut self, room: &mut Room) {
        let now = crate::now();
        if self.upload.next_probe.is_some_and(|at| now < at) {
            return;
        }
        // 数据交给系统后仍可能在出口排队，等待对端确认时也要测量。
        let Some(last) = self.upload.recent else {
            return;
        };
        let video = &self.queues[VIDEO].packets;
        let bulk = &self.queues[BULK].packets;
        let busy = !video.is_empty() || !bulk.is_empty();
        if !busy && now.saturating_duration_since(last.at) > RECENT {
            return;
        }
        let audio = self.upload.audio_active(now);
        if last.bulk && video.is_empty() && !audio && self.upload.sample_bulk(room, now, last.addr)
        {
            return;
        }
        let (target, ceiling) = match video.front() {
            Some(Datagram {
                to: Destination::Video(targets, index),
                ..
            }) => (
                targets[*index],
                VIDEO_RATE * targets.len() + usize::from(!bulk.is_empty()) * BULK_RATE,
            ),
            _ => (last.addr, BULK_RATE),
        };
        let call_file = audio && last.bulk && video.is_empty();
        let Some(probe) = room.upload_probe(now, target, call_file) else {
            return;
        };
        let Some(packet) = probe.packet else {
            self.wait_for_probe(now, probe, call_file);
            return;
        };
        if call_file {
            self.upload
                .sample_call_file(now, probe.delay, probe.base_rtt);
        } else {
            let demand = if last.bulk {
                busy || !audio || self.upload.rate < ONE_PACKET_RATE
            } else {
                let small_video = bulk.is_empty() && video.len() <= 2;
                busy && (self.upload.fast_start || !audio || !small_video)
            };
            self.upload.sample(now, probe.delay, ceiling, demand);
        }
        self.enqueue(target, packet, Delivery::Control);
    }

    fn wait_for_probe(&mut self, now: Instant, probe: UploadProbe, call_file: bool) {
        if self.upload.next_probe.is_none() {
            return;
        }
        // 多个目标共用出口。明显超时后，不等这个目标回包才限制其他目标。
        if call_file {
            if probe.delay < Duration::from_millis(12) {
                self.upload.next_probe = Some(now + Duration::from_millis(12));
                return;
            }
            self.upload.back_off_file(
                now,
                probe.delay.min(self.upload.last_delay),
                probe.base_rtt <= UploadProbe::SHORT_RTT,
            );
        }
        self.upload.pause_bulk(now);
    }

    fn urgent(&self) -> bool {
        self.queues[..VIDEO].iter().any(|q| !q.packets.is_empty())
    }

    fn file_pause_until(&self, now: Instant) -> Option<Instant> {
        if !self.upload.audio_active(now) || !self.queues[VIDEO].packets.is_empty() {
            return None;
        }
        self.upload
            .file_backoff
            .map(|at| at + Duration::from_millis(130))
            .filter(|at| *at > now)
    }

    fn paced_until(&self, now: Instant) -> Option<Instant> {
        // 空队列重新入包会重置发送时钟，仍需遵守上次探测触发的暂停。
        let burst = if self.upload.audio_active(now) && self.queues[VIDEO].packets.is_empty() {
            self.upload.call_burst()
        } else {
            BURST
        };
        let due = self.upload.due.unwrap_or(now);
        let pace = (due > now + burst).then(|| due - burst / 2);
        pace.max(self.file_pause_until(now))
    }

    pub async fn writable(&self) -> io::Result<()> {
        if !self.urgent()
            && let Some(at) = self.paced_until(Instant::now())
        {
            tokio::time::sleep_until(at.into()).await;
        }
        self.socket.writable().await
    }

    pub fn enqueue(&mut self, to: SocketAddr, packet: Bytes, delivery: Delivery) {
        self.push(Datagram {
            to: Destination::One(to),
            packet,
            delivery,
        });
    }

    pub fn enqueue_video(
        &mut self,
        targets: Arc<[SocketAddr]>,
        packet: Bytes,
        deadline: Instant,
        parity: bool,
    ) {
        // 同一帧的分片共用截止时间。新画面入队时若前面的画面已积压，
        // 优先保留原始分片。大关键帧本身发送较慢，不能因此丢弃它的纠错包。
        if parity && self.video_backlog(deadline) >= VIDEO_BACKLOG {
            self.dropped += targets.len() as u64;
            return;
        }
        self.push(Datagram {
            to: Destination::Video(targets, 0),
            packet,
            delivery: if parity {
                Delivery::VideoParity(deadline)
            } else {
                Delivery::Video(deadline)
            },
        });
    }

    fn video_backlog(&self, deadline: Instant) -> Duration {
        match self.queues[VIDEO].packets.front().map(|d| d.delivery) {
            Some(Delivery::Video(first) | Delivery::VideoParity(first)) => {
                deadline.saturating_duration_since(first)
            }
            _ => Duration::ZERO,
        }
    }

    fn push(&mut self, datagram: Datagram) {
        let (index, cap) = match datagram.delivery {
            Delivery::Voice(_) | Delivery::Microphone(_) => (VOICE, 1024),
            Delivery::SystemAudio(_) => (SYSTEM_AUDIO, 256),
            Delivery::Control => (CONTROL, 4096),
            Delivery::Video(_) | Delivery::VideoParity(_) => (VIDEO, 2048),
            // 极低速时，一轮端口预测可能占满两轮间隔，文件连一片也发不出。
            Delivery::Prediction if !self.bulk_constrained() => (BULK, 1024),
            // 桥接转发不经过本机的可靠窗口。保留约一批分片，避免上游重传持续积压。
            Delivery::Low | Delivery::Prediction => {
                let bytes = self.upload.rate * BULK_BATCH.as_millis() as usize / 1000;
                (BULK, (bytes / MAX_DATAGRAM).clamp(2, 1024))
            }
        };
        let q = &mut self.queues[index].packets;
        if q.len() >= cap {
            self.dropped += datagram.remaining();
            if index >= CONTROL {
                return;
            }
            q.pop_front();
        }
        if index >= VIDEO {
            self.track_upload(&datagram);
        }
        if matches!(datagram.delivery, Delivery::Prediction) {
            self.predictions += 1;
        }
        self.queues[index].packets.push_back(datagram);
    }

    fn track_upload(&mut self, datagram: &Datagram) {
        let now = crate::now();
        let bulk = matches!(datagram.delivery, Delivery::Low);
        if matches!(datagram.delivery, Delivery::Video(_)) || bulk {
            self.upload.recent = Some(UploadTarget {
                at: now,
                addr: datagram.address(false),
                bulk,
            });
        }
        if self.bulk_queue().is_none() && self.upload.due.is_some_and(|t| t < now) {
            self.upload.due = None;
        }
    }

    pub fn mute(&mut self) {
        self.queues[VOICE]
            .packets
            .retain(|d| !matches!(d.delivery, Delivery::Microphone(_)));
    }

    #[cfg(windows)]
    pub fn clear_screen(&mut self, stream: [u8; 16]) {
        self.upload.saturated_since = None;
        self.upload.lost_video = None;
        for index in [SYSTEM_AUDIO, VIDEO] {
            self.queues[index]
                .packets
                .retain(|d| d.packet.get(5..21) != Some(stream.as_slice()));
        }
    }

    #[cfg(windows)]
    pub fn take_drained_video_loss(&mut self) -> Option<[u8; 16]> {
        if self.queues[VIDEO].packets.is_empty() {
            return self.upload.lost_video.take();
        }
        None
    }

    #[cfg(windows)]
    pub fn take_video_loss(&mut self, stream: [u8; 16]) -> bool {
        self.upload.lost_video.take() == Some(stream)
    }

    #[cfg(windows)]
    pub fn start_video_step(&mut self, bytes_per_second: usize) {
        // 低档的小帧很容易瞬间发完，调度速率可能远高于真实上行。
        // 首张大关键帧沿用较低速率，再用原有的往返延迟反馈逐渐提速。
        let rate = bytes_per_second.max(Upload::LOW_RATE);
        if self.upload.rate > rate {
            tracing::debug!(
                previous_bps = self.upload.rate * 8,
                next_bps = rate * 8,
                "升档首帧沿用较低的出口速率"
            );
            self.upload.rate = rate;
            self.upload.fast_start = true;
        }
    }

    #[cfg(windows)]
    pub fn video_feedback(
        &self,
        room: &Room,
        stream: [u8; 16],
        audio: bool,
        expired: bool,
    ) -> Observation {
        let now = Instant::now();
        let (queued, pending) = self.video_queue(now, stream);
        let paths = room.screen_paths();
        // 只用本流队头分片当时的副本数判定积压。升档时以当前已确认的第一跳为准。
        let copies = pending.unwrap_or(paths.copies);
        let budget = (self.upload.rate / copies.max(1)).min(VIDEO_RATE);
        let feedback = if expired || pending.is_some() {
            let saturated = self
                .upload
                .saturated_since
                .map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
            Feedback::Backlog {
                expired,
                budget,
                saturated,
                audio,
            }
        } else {
            self.recovery_feedback(now, queued, paths, budget)
        };
        Observation {
            feedback,
            copies,
            queued,
            expired: self.queues[VIDEO].expired,
            extra_rtt: self
                .upload
                .last_delay
                .max(paths.max_extra_rtt.unwrap_or_default()),
        }
    }

    #[cfg(windows)]
    fn video_queue(&self, now: Instant, stream: [u8; 16]) -> (Duration, Option<usize>) {
        let Some(Datagram {
            to: Destination::Video(targets, _),
            delivery: Delivery::Video(end) | Delivery::VideoParity(end),
            packet,
            ..
        }) = self.queues[VIDEO].packets.front()
        else {
            return (Duration::ZERO, None);
        };
        let queued = now.saturating_duration_since(*end - bork_core::room::VIDEO_MAX_AGE);
        let delayed = queued >= VIDEO_BACKLOG && packet.get(5..21) == Some(stream.as_slice());
        (queued, delayed.then_some(targets.len()))
    }

    #[cfg(windows)]
    fn recovery_feedback(
        &self,
        now: Instant,
        queued: Duration,
        paths: bork_core::room::ScreenPaths,
        budget: usize,
    ) -> Feedback {
        if paths.copies == 0 {
            return Feedback::Hold("暂无发送目标");
        }
        if paths.max_extra_rtt.is_none() {
            return Feedback::Hold("等待首跳确认共享参数或取得延迟样本");
        }
        if self
            .upload
            .next_probe
            .is_none_or(|at| now.saturating_duration_since(at) > Duration::from_millis(400))
        {
            return Feedback::Hold("缺少近期上行探测");
        }
        if queued >= Duration::from_millis(80) {
            return Feedback::Hold("视频队列尚未排空");
        }
        if !paths.stable() || self.upload.last_delay > Duration::from_millis(20) {
            return Feedback::Hold("额外往返延迟偏高");
        }
        Feedback::Stable(budget)
    }

    pub fn clear(&mut self) {
        for queue in &mut self.queues {
            queue.packets.clear();
        }
        self.upload = Upload::default();
    }

    fn send(&mut self, index: usize) -> io::Result<bool> {
        let queue = &mut self.queues[index];
        let Some(d) = queue.packets.front() else {
            return Ok(false);
        };
        let now = crate::now();
        if matches!(d.delivery, Delivery::VideoParity(_))
            && self.upload.last_delay > Duration::from_millis(20)
        {
            self.dropped += d.remaining();
            queue.packets.pop_front();
            return Ok(true);
        }
        if d.expired(now) {
            #[cfg(windows)]
            if matches!(d.delivery, Delivery::Video(_)) {
                self.upload.lost_video = d.packet.get(5..21).and_then(|id| id.try_into().ok());
            }
            queue.expired += d.remaining();
            self.dropped += d.remaining();
            queue.packets.pop_front();
            return Ok(true);
        }
        let to = d.address(self.addr.is_ipv6());
        let send = || self.socket.try_send_to(&d.packet, to);
        #[cfg(test)]
        let mut send = || match &mut self.captured {
            Some(packets) => {
                packets.push((index, to, d.packet.clone()));
                Ok(d.packet.len())
            }
            None => send(),
        };
        if let Err(err) = send() {
            if err.kind() == io::ErrorKind::WouldBlock {
                return Err(err);
            }
            self.dropped += 1;
        }
        self.upload.charge(d, now);
        if !queue.packets[0].advance() {
            queue.packets.pop_front();
        }
        Ok(true)
    }

    fn bulk_queue(&self) -> Option<usize> {
        let video = !self.queues[VIDEO].packets.is_empty();
        let bulk = !self.queues[BULK].packets.is_empty();
        // 画面积压时，每发约八个满包才穿插一份文件或图片分片。
        // 小预测帧可能只有几百字节，按包数轮流发送会让它们错过播放时间。
        match (video, bulk) {
            (false, false) => None,
            (true, false) => Some(VIDEO),
            (true, true) if self.upload.video_bytes < 8 * MAX_DATAGRAM => Some(VIDEO),
            _ => Some(BULK),
        }
    }

    fn flush_urgent(&mut self) -> io::Result<()> {
        for (index, budget) in [(VOICE, 64), (SYSTEM_AUDIO, 16), (CONTROL, 16)] {
            if index == SYSTEM_AUDIO && !self.queues[VOICE].packets.is_empty() {
                continue;
            }
            for _ in 0..budget {
                if !self.send(index)? {
                    break;
                }
            }
        }
        Ok(())
    }

    pub fn flush(&mut self) {
        if self.flush_urgent().is_err() || self.urgent() {
            return;
        }
        // 发送大帧期间也要频繁回到事件循环处理输入。
        for _ in 0..40 {
            let Some(index) = self.bulk_queue() else {
                break;
            };
            if self.paced_until(crate::now()).is_some() || self.send(index).is_err() {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn file_backoff_leaves_voice_live_and_does_not_restart_on_each_probe() {
        let mut endpoint = Endpoint::bind(([127, 0, 0, 1], 0).into()).unwrap();
        endpoint.socket.writable().await.unwrap();
        let now = Instant::now();
        endpoint.upload.last_audio = Some(now);
        endpoint
            .upload
            .sample_call_file(now, Duration::from_millis(70), Duration::from_millis(50));
        for _ in 0..2 {
            endpoint.enqueue(endpoint.addr, Bytes::from_static(b"file"), Delivery::Low);
        }
        let other = ([127, 0, 0, 1], 1).into();
        endpoint.enqueue(other, Bytes::from_static(b"forwarded"), Delivery::Low);
        assert_eq!(endpoint.dropped, 1);
        assert_eq!(endpoint.upload.recent.unwrap().addr, endpoint.addr);
        endpoint.enqueue(
            endpoint.addr,
            Bytes::from_static(b"control"),
            Delivery::Control,
        );
        endpoint.enqueue(
            endpoint.addr,
            Bytes::from_static(b"voice"),
            Delivery::Microphone(now + Duration::from_secs(1)),
        );
        endpoint.flush();
        assert!(endpoint.queues[VOICE].packets.is_empty());
        assert!(endpoint.queues[CONTROL].packets.is_empty());
        assert_eq!(endpoint.queues[BULK].packets.len(), 2);
        let resume = endpoint.paced_until(now).unwrap();
        endpoint.upload.sample_call_file(
            now + Duration::from_millis(50),
            Duration::from_millis(80),
            Duration::from_millis(50),
        );
        assert_eq!(
            endpoint.paced_until(now + Duration::from_millis(50)),
            Some(resume)
        );
        endpoint.upload.last_audio = Some(resume);
        assert!(endpoint.paced_until(resume).is_none());
        endpoint.upload.rate = Upload::MIN_RATE;
        endpoint.upload.back_off_file(
            now + Duration::from_secs(1),
            Duration::from_millis(80),
            false,
        );
        assert_eq!(endpoint.upload.rate, Upload::MIN_FILE_RATE);

        // 距离上次文件入队已超过近期窗口，仍在等下一片的发送额度。
        endpoint.upload.recent.as_mut().unwrap().at = now - Duration::from_millis(150);
        assert!(endpoint.bulk_constrained());
        endpoint.enqueue(other, Bytes::from_static(b"probe"), Delivery::Prediction);
        assert_eq!(endpoint.queues[BULK].packets.len(), 2);
        assert_eq!(endpoint.predictions, 0);

        // 退让后一直没发出文件数据，即使排队消退也应留在原速。
        endpoint.upload.sample_call_file(
            now + Duration::from_millis(1500),
            Duration::ZERO,
            Duration::from_millis(50),
        );
        assert_eq!(endpoint.upload.rate, Upload::MIN_FILE_RATE);
    }

    #[test]
    fn clearing_a_short_queue_restores_the_previous_video_budget() {
        let start = Instant::now();
        let mut upload = Upload {
            next_probe: Some(start),
            rate: 900_000,
            ..Upload::default()
        };
        // 5 Mbps 复测中一次短时排队的尾部。清空后应在画面发送时限内恢复正常发送。
        let delays = [25, 31, 32, 44, 26, 33]
            .into_iter()
            .chain(std::iter::repeat_n(1, 20));
        for (n, delay) in delays.enumerate() {
            upload.sample(
                start + Duration::from_millis(n as u64 * 20),
                Duration::from_millis(delay),
                VIDEO_RATE,
                true,
            );
        }
        assert_eq!(upload.rate, VIDEO_RATE);
    }

    #[test]
    fn isolated_delays_after_a_window_switch_do_not_collapse_the_rate() {
        let start = Instant::now();
        let mut upload = Upload {
            next_probe: Some(start),
            rate: 160_000,
            ..Upload::default()
        };
        // 2 Mbps 切窗实测。画面基本静止，个别空闲探测延迟比发送期间还高。
        for (n, delay) in [24, 3, 27, 3, 22, 5, 23, 2, 26, 3].into_iter().enumerate() {
            upload.sample(
                start + Duration::from_millis(n as u64 * 40),
                Duration::from_millis(delay),
                VIDEO_RATE,
                n % 2 == 1,
            );
        }
        assert!(upload.rate >= 160_000);
    }

    #[test]
    fn batched_feedback_allows_progress_but_a_stalled_uplink_backs_off() {
        let mut upload = Upload::default();
        let start = Instant::now();
        // 每 20 ms 成批交付，既可能扫过各个位置，也可能一直在批次开始时发出。
        let delays = [0, 17, 12, 8, 4]
            .into_iter()
            .cycle()
            .take(20)
            .chain(std::iter::repeat_n(13, 60));
        for (n, delay) in delays.enumerate() {
            upload.sample(
                start + Duration::from_millis(n as u64 * 20),
                Duration::from_millis(delay),
                VIDEO_RATE,
                true,
            );
        }
        let clear = upload.rate;
        assert_eq!(clear, VIDEO_RATE);
        for n in 1..=4 {
            upload.sample(
                start + Duration::from_millis(1600 + n * 50),
                Duration::from_millis(n * 50),
                VIDEO_RATE,
                true,
            );
        }
        let congested = upload.rate;
        assert!(congested < 32_000);
        for n in 1..=10 {
            upload.sample(
                start + Duration::from_millis(1800 + n * 100),
                Duration::ZERO,
                VIDEO_RATE,
                true,
            );
        }
        assert!(upload.rate > congested);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn expired_static_frame_requests_one_key_after_drain() {
        let mut endpoint = Endpoint::bind(([127, 0, 0, 1], 0).into()).unwrap();
        endpoint.enqueue_video(
            vec![endpoint.addr].into(),
            Bytes::from_static(&[7; 100]),
            Instant::now(),
            true,
        );
        endpoint.send(VIDEO).unwrap();
        assert_eq!(endpoint.take_drained_video_loss(), None);
        for _ in 0..2 {
            endpoint.enqueue_video(
                vec![endpoint.addr].into(),
                Bytes::from_static(&[7; 100]),
                Instant::now(),
                false,
            );
        }
        endpoint.send(VIDEO).unwrap();
        assert_eq!(endpoint.take_drained_video_loss(), None);
        endpoint.send(VIDEO).unwrap();
        assert_eq!(endpoint.take_drained_video_loss(), Some([7; 16]));
        assert_eq!(endpoint.take_drained_video_loss(), None);
    }

    #[tokio::test]
    async fn video_pacing_never_holds_audio_or_expands_the_queue_per_viewer() {
        let mut endpoint = Endpoint::bind(([127, 0, 0, 1], 0).into()).unwrap();
        endpoint.socket.writable().await.unwrap();
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        let targets: Arc<[_]> = vec![endpoint.addr; 49].into();
        for _ in 0..233 {
            endpoint.enqueue_video(
                targets.clone(),
                Bytes::from_static(&[1; 1200]),
                later,
                false,
            );
        }
        endpoint.upload.due = Some(later);
        endpoint.enqueue(endpoint.addr, Bytes::from_static(&[2; 1100]), Delivery::Low);
        endpoint.enqueue(
            endpoint.addr,
            Bytes::from_static(b"mic"),
            Delivery::Microphone(later),
        );
        endpoint.enqueue(
            endpoint.addr,
            Bytes::from_static(b"old"),
            Delivery::Voice(now),
        );
        endpoint.enqueue(
            endpoint.addr,
            Bytes::from_static(b"system"),
            Delivery::SystemAudio(later),
        );
        endpoint.enqueue(
            endpoint.addr,
            Bytes::from_static(b"relay"),
            Delivery::Voice(later),
        );
        endpoint.mute();
        endpoint.flush();
        assert_eq!(endpoint.expired_media(), (1, 0));
        assert_eq!(endpoint.dropped, 1);
        assert_eq!(endpoint.queues[VIDEO].packets.len(), 233);
        assert_eq!(endpoint.queues[BULK].packets.len(), 1);
        assert!(endpoint.queues[VOICE].packets.is_empty());
        let mut buf = [0; 8];
        for expected in [b"relay".as_slice(), b"system"] {
            let (n, _) =
                tokio::time::timeout(Duration::from_secs(1), endpoint.socket.recv_from(&mut buf))
                    .await
                    .expect("代转语音应先于系统声音发出")
                    .unwrap();
            assert_eq!(&buf[..n], expected);
        }
    }
}
