#[cfg(windows)]
use crate::screen::{Feedback, Observation};
use bork_core::{
    protocol::MAX_DATAGRAM,
    room::{Delivery, Room},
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
            Delivery::Voice(end) | Delivery::Microphone(end) | Delivery::Video(end) => now >= end,
            _ => false,
        }
    }
}

// 限制连续写入内核的时间跨度。多次 flush 或套接字持续可写都不会提前补满额度。
const BURST: Duration = Duration::from_millis(4);

const FILE_RATE: usize = 3_000_000;
const VIDEO_RATE: usize = 525_000; // 每份最多 4.2 Mbps，含包头，允许短时追赶 3.2 Mbps 的编码输出。

#[derive(Default)]
struct Upload {
    next_probe: Option<Instant>,
    due: Option<Instant>, // 视频与文件共享一个时钟，窄带时避免两路同时抢发大包。
    video_bytes: usize,   // 上一次发文件分片后，已发送的视频字节数。
    recent: Option<(Instant, SocketAddr)>,
    fast_start: bool, // 初始或长停顿刚恢复时，允许比正常通话更快地加速。
    sent_audio: bool, // 本次探测期间有语音或系统声音需要优先送达。
    last_delay: Duration,
    saturated_since: Option<Instant>, // 后台发送降到最低速后仍明显排队的起点。
    #[cfg(windows)]
    lost_video: Option<[u8; 16]>, // 最近因本机分片过期而需要新关键帧的流。
    rate: usize,                      // 每秒字节数，按出口计入每一份转发。
}

impl Upload {
    const LOW_RATE: usize = 48_000; // 以这个速率送完一个满分片约需 25 ms。
    const SLOW_PROBE_RATE: usize = 16_000;
    const MIN_RATE: usize = 6_000; // 极窄上行也允许文件缓慢前进。

    fn sample(&mut self, now: Instant, extra: Duration, ceiling: usize, busy: bool) {
        let idle = self
            .next_probe
            .is_none_or(|at| now.saturating_duration_since(at) > Duration::from_secs(2));
        if idle {
            // 初次发送还不清楚上行容量。先留出同时发送麦克风和立体声的余量。
            self.rate = Self::LOW_RATE;
            self.fast_start = true;
        } else {
            self.adjust(extra, busy);
        }
        self.sent_audio = false;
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
            0..=Self::SLOW_PROBE_RATE => 107,
            rate if self.fast_start || rate > 800_000 => 17,
            rate if rate < Self::LOW_RATE => 47,
            _ => 33,
        });
        let scheduled = self.next_probe.unwrap_or(now) + period;
        self.next_probe = Some(if scheduled <= now {
            now + period
        } else {
            scheduled
        });
    }

    fn adjust(&mut self, extra: Duration, busy: bool) {
        // 成批交付也会出现十几毫秒等待。等待增长时退让，已经在回落时避免反复减速。
        let ms = extra.as_millis();
        let previous = self.last_delay.as_millis();
        // 讲话时，达到 1.6 Mbps 就结束快速提速。
        // 否则首张关键帧还在传输，出口速率可能在一次往返内超过上行容量。
        if self.sent_audio && self.rate >= 200_000 {
            self.fast_start = false;
        }
        // 窗口切换结束后，空队列也测到过零星的 20～30 ms 抖动。
        // 此时不因孤立样本降速。连续排队或明显的长等待仍需退让。
        if !self.sent_audio && !busy && previous <= 20 && ms <= 35 {
            return;
        }
        if ms > 20 {
            self.back_off(ms, previous);
        } else if self.delay_growing(ms, previous) {
            // 起步时从空队列突然转为排队，先撤回最近一次提速。
            // 已在周期性成批交付的链路上，小步退让即可。
            let divisor = match (self.fast_start, previous) {
                (true, 0..=2) => 5,
                _ if ms >= 14 => 8,
                _ => 16,
            };
            self.rate -= self.rate / divisor;
        } else if busy {
            self.increase(ms, previous);
        }
    }

    fn delay_growing(&self, ms: u128, previous: u128) -> bool {
        // 在 500 kbps 链路上，单个 1200 字节的分片就要近 20 ms 才能发完。
        // 低速时保留一包的余量。
        let threshold = if self.sent_audio { 8 } else { 12 };
        self.rate >= Self::LOW_RATE && ms >= threshold && ms > previous + 1
    }

    fn increase(&mut self, ms: u128, previous: u128) {
        // 成批交付时，探测包可能连续落在相同位置。起步允许小步试探平稳的延迟，
        // 连续两次都几乎没有排队才大步加速，避免刚退让就再次把队列填满。
        // 极低速时两次测量相隔更久。队列已排空时及时恢复，不让音视频在本机继续积压。
        let slow = self.rate <= Self::SLOW_PROBE_RATE;
        // 语音每 10 ms 发一包，排队达到半个语音帧时先让网络消化已发数据。
        if self.sent_audio && ms >= 5 && !self.fast_start {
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
            if previous <= 35 || ms > previous + 1 {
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
            _ if matches!(d.delivery, Delivery::Voice(_) | Delivery::Microphone(_)) => {
                // 发出语音时减少后台积攒的突发额度，给下一个 10 ms 语音帧留空隙。
                self.due = self.due.map(|due| due.max(now - BURST / 2));
                self.sent_audio = true;
                return;
            }
            _ if matches!(d.delivery, Delivery::Low | Delivery::Prediction) => {
                self.video_bytes = 0;
                FILE_RATE
            }
            _ => return,
        };
        let rate = if self.next_probe.is_some() {
            self.rate.min(ceiling)
        } else {
            ceiling
        };
        let elapsed = Duration::from_nanos(bytes as u64 * 1_000_000_000 / rate as u64);
        // Windows 计时器可能晚约 15 ms 才唤醒。只补回排队期间实际经过的时间，限制长停顿后的突发。
        let start = self.due.unwrap_or(now).max(now - Duration::from_millis(12));
        self.due = Some(start + elapsed);
    }
}

#[derive(Default)]
struct Queue {
    packets: VecDeque<Datagram>,
    expired: u64,
}

pub(crate) struct Endpoint {
    pub socket: UdpSocket,
    pub addr: SocketAddr,
    queues: [Queue; 4],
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

    pub fn expired_media(&self) -> (u64, u64) {
        (self.queues[0].expired, self.queues[2].expired)
    }

    pub fn probe_upload(&mut self, room: &mut Room) {
        let now = Instant::now();
        if self.upload.next_probe.is_some_and(|at| now < at) {
            return;
        }
        // 文件以 32 KiB 停等分块发送。只在新块入队时测 RTT 总会碰上空队列，
        // 还要覆盖交给系统后、等待对端确认的这段时间。
        let Some((last, target)) = self.upload.recent else {
            return;
        };
        let video = &self.queues[2].packets;
        let file = &self.queues[3].packets;
        let busy = !video.is_empty() || !file.is_empty();
        if !busy && now.saturating_duration_since(last) > Duration::from_millis(120) {
            return;
        }
        let (target, ceiling) = match video.front() {
            Some(Datagram {
                to: Destination::Video(targets, index),
                ..
            }) => (
                targets[*index],
                VIDEO_RATE * targets.len() + usize::from(!file.is_empty()) * FILE_RATE,
            ),
            _ => (target, FILE_RATE),
        };
        if let Some(probe) = room.upload_probe(now, target) {
            let extra = probe.extra_rtt;
            if let Some(packet) = probe.packet {
                // 讲话时小画面可能只用一两个包。发得完这些包，不足以证明还能加速。
                let small_video = file.is_empty() && video.len() <= 2;
                let probe_capacity =
                    busy && (self.upload.fast_start || !self.upload.sent_audio || !small_video);
                self.upload.sample(now, extra, ceiling, probe_capacity);
                self.enqueue(target, packet, Delivery::Control);
            } else if self.upload.next_probe.is_some() {
                // 同一次探测还没收到回复。让视频和文件短暂停发，给语音让路。
                // 等完整的往返时间再调速，避免把同一包的等待时间反复当成拥塞。
                let retry = now + Duration::from_millis(12);
                self.upload.next_probe = Some(retry);
                self.upload.due = Some(self.upload.due.unwrap_or(now).max(retry + BURST));
            }
        }
    }

    fn urgent(&self) -> bool {
        !self.queues[0].packets.is_empty() || !self.queues[1].packets.is_empty()
    }

    fn paced_until(&self, now: Instant) -> Option<Instant> {
        let due = self.upload.due?;
        (due > now + BURST).then(|| due - BURST / 2)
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

    pub fn enqueue_video(&mut self, targets: Arc<[SocketAddr]>, packet: Bytes, deadline: Instant) {
        self.push(Datagram {
            to: Destination::Video(targets, 0),
            packet,
            delivery: Delivery::Video(deadline),
        });
    }

    fn push(&mut self, datagram: Datagram) {
        let (index, cap) = match datagram.delivery {
            Delivery::Voice(_) | Delivery::Microphone(_) => (0, 1024),
            Delivery::Control => (1, 4096),
            Delivery::Video(_) => (2, 2048),
            Delivery::Low | Delivery::Prediction => (3, 1024),
        };
        if index >= 2 {
            self.track_upload(&datagram);
        }
        let q = &mut self.queues[index].packets;
        if q.len() >= cap {
            self.dropped += datagram.remaining();
            if index > 0 {
                return;
            }
            q.pop_front();
        }
        if matches!(datagram.delivery, Delivery::Prediction) {
            self.predictions += 1;
        }
        q.push_back(datagram);
    }

    fn track_upload(&mut self, datagram: &Datagram) {
        let now = Instant::now();
        if matches!(datagram.delivery, Delivery::Video(_))
            || matches!(datagram.delivery, Delivery::Low) && datagram.packet.len() >= 1000
        {
            self.upload.recent = Some((now, datagram.address(false)));
        }
        if self.bulk_queue().is_none() && self.upload.due.is_some_and(|t| t < now) {
            self.upload.due = None;
        }
    }

    pub fn mute(&mut self) {
        self.queues[0]
            .packets
            .retain(|d| !matches!(d.delivery, Delivery::Microphone(_)));
    }

    #[cfg(windows)]
    pub fn clear_screen(&mut self, stream: [u8; 16]) {
        self.upload.saturated_since = None;
        self.upload.lost_video = None;
        for index in [0, 2] {
            self.queues[index]
                .packets
                .retain(|d| d.packet.get(5..21) != Some(stream.as_slice()));
        }
    }

    #[cfg(windows)]
    pub fn take_drained_video_loss(&mut self) -> Option<[u8; 16]> {
        if self.queues[2].packets.is_empty() {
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
            expired: self.queues[2].expired,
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
            delivery: Delivery::Video(end),
            packet,
            ..
        }) = self.queues[2].packets.front()
        else {
            return (Duration::ZERO, None);
        };
        let queued = now.saturating_duration_since(*end - bork_core::room::VIDEO_MAX_AGE);
        let delayed =
            queued >= Duration::from_millis(150) && packet.get(5..21) == Some(stream.as_slice());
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
        let now = Instant::now();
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
        let socket = &self.socket;
        let ipv6 = self.addr.is_ipv6();
        if let Err(err) = socket.try_send_to(&d.packet, d.address(ipv6)) {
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
        let video = !self.queues[2].packets.is_empty();
        let file = !self.queues[3].packets.is_empty();
        // 小画面的预测帧可能只有几百字节。按字节分配，避免文件挤掉连续画面。
        match (video, file) {
            (false, false) => None,
            (true, false) => Some(2),
            (true, true) if self.upload.video_bytes < 3 * MAX_DATAGRAM => Some(2),
            _ => Some(3),
        }
    }

    fn flush_urgent(&mut self) -> io::Result<()> {
        for (index, budget) in [(0, 64), (1, 16)] {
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
            if self.paced_until(Instant::now()).is_some() || self.send(index).is_err() {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for _ in 0..2 {
            endpoint.enqueue_video(
                vec![endpoint.addr].into(),
                Bytes::from_static(&[7; 100]),
                Instant::now(),
            );
        }
        endpoint.send(2).unwrap();
        assert_eq!(endpoint.take_drained_video_loss(), None);
        endpoint.send(2).unwrap();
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
            endpoint.enqueue_video(targets.clone(), Bytes::from_static(&[1; 1200]), later);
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
            Delivery::Voice(later),
        );
        endpoint.mute();
        endpoint.flush();
        assert_eq!(endpoint.expired_media(), (1, 0));
        assert_eq!(endpoint.dropped, 1);
        assert_eq!(endpoint.queues[2].packets.len(), 233);
        assert_eq!(endpoint.queues[3].packets.len(), 1);
        assert!(endpoint.queues[0].packets.is_empty());
        let mut buf = [0; 8];
        let (n, _) =
            tokio::time::timeout(Duration::from_secs(1), endpoint.socket.recv_from(&mut buf))
                .await
                .expect("系统声音应直接发出")
                .unwrap();
        assert_eq!(&buf[..n], b"system");
    }
}
