mod delay;
use super::{Path, PeerId};
use crate::protocol::{Control, Handshake, Reception, Session, SessionHello, VoiceLoss};
use bytes::Bytes;
use delay::Delays;
pub use delay::{VoiceFeedback, VoicePressure};
use std::time::{Duration, Instant};

pub(super) const PING_INTERVAL: Duration = Duration::from_secs(1);
pub(super) const FAILOVER: Duration = Duration::from_millis(2500);
pub(super) const TIMEOUT: Duration = Duration::from_secs(8);
pub(super) const PROBE_GRACE: Duration = Duration::from_millis(120);
// 只限制同一会话中正在等回包的路径。其他地址仍可由发现任务再次发起握手。
const DIRECT_CHECKS: usize = 4;

struct PathCheck {
    path: Path,
    since: Instant,
    ping: Option<(u64, Instant)>,
    previous_ping: Option<(u64, Instant)>, // 往返超过一个心跳周期时，仍能核对上一轮的回复。
    upload_ping: Option<(u64, Instant)>,   // 上传和回程复查共用，只能在已确认的主路径上采样。
    missed_probe: Option<Instant>,         // 最近一次探测超时后重测的时刻，随路径一起更换。
    rebinding: bool,                       // 只响应通过本会话认证的新源 Ping，不定时向该地址发包。
}

impl PathCheck {
    fn new(path: Path, now: Instant) -> Self {
        Self {
            path,
            since: now,
            ping: None,
            previous_ping: None,
            upload_ping: None,
            missed_probe: None,
            rebinding: false,
        }
    }

    fn probe(&mut self, session: &mut Session, now: Instant, output: &mut Vec<Outbound>) -> bool {
        if self
            .ping
            .is_some_and(|(_, sent)| now - sent < PING_INTERVAL)
        {
            return false;
        }
        self.send_ping(session, now, output)
    }

    fn send_ping(
        &mut self,
        session: &mut Session,
        now: Instant,
        output: &mut Vec<Outbound>,
    ) -> bool {
        let Some((seq, packet)) = session.ping() else {
            return false;
        };
        // 长路径的回复可能跨过两次心跳。给较早的请求留出故障切换等待期，
        // 否则每个回复都可能刚好在对应的序号被替换后到达。
        let previous = self.ping.replace((seq, now));
        if self
            .previous_ping
            .is_none_or(|(_, sent)| now - sent >= FAILOVER)
        {
            self.previous_ping = previous;
        }
        output.push(Outbound::new(self.path, packet));
        true
    }

    fn confirm(&mut self, seq: u64) -> Option<Instant> {
        if let Some((_, sent)) = self.ping.take_if(|(expected, _)| *expected == seq) {
            // 最新一轮已成功，旧回复不能再更新 RTT 或延长路径寿命。
            self.previous_ping = None;
            return Some(sent);
        }
        Some(
            self.previous_ping
                .take_if(|(expected, _)| *expected == seq)?
                .1,
        )
    }
}

pub(super) struct Outbound {
    pub path: Path,
    pub packet: Bytes,
    pub low: bool,
}

pub struct UploadProbe {
    pub packet: Option<Bytes>, // 前一个 Ping 已超出通常往返时间时，先退让，仍等原来的 Pong。
    pub delay: Duration,       // 估计的额外排队时间，等待回复时使用暂测值。
    pub base_rtt: Duration,    // 用于限制同一往返期间的加速次数。
}

impl UploadProbe {
    pub const SHORT_RTT: Duration = Duration::from_millis(26);
}

impl Outbound {
    pub fn new(path: Path, bytes: impl Into<Bytes>) -> Self {
        Self {
            path,
            packet: bytes.into(),
            low: false,
        }
    }
}

enum Exchange {
    Waiting(Handshake),
    Ready(Session),
}

pub(super) struct Link {
    exchange: Exchange,
    primary: PathCheck,
    candidates: Vec<PathCheck>,
    pub last_rx: Instant,
    sample: Option<(Instant, Instant)>, // 最近一次采用的探测发出时刻与收到回复的时刻。
    started: Instant,
    delays: Delays,
}

pub(super) enum Outcome {
    Ignore,
    Leave,
    Confirmed,
}

impl Link {
    pub fn initiating(handshake: Handshake, path: Path, now: Instant) -> Self {
        Self::new(Exchange::Waiting(handshake), path, now)
    }

    pub fn responding(session: Session, path: Path, now: Instant) -> Self {
        Self::new(Exchange::Ready(session), path, now)
    }

    fn new(exchange: Exchange, path: Path, now: Instant) -> Self {
        Self {
            exchange,
            primary: PathCheck::new(path, now),
            candidates: vec![],
            last_rx: now,
            sample: None,
            started: now,
            delays: Delays::default(),
        }
    }

    pub fn path(&self) -> Path {
        self.primary.path
    }

    pub fn accepts(&self, path: Path) -> bool {
        self.path() == path || self.candidates.iter().any(|check| check.path == path)
    }

    pub fn session(&mut self) -> Option<&mut Session> {
        match &mut self.exchange {
            Exchange::Ready(session) => Some(session),
            Exchange::Waiting(_) => None,
        }
    }

    pub fn hello(&self) -> &SessionHello {
        match &self.exchange {
            Exchange::Ready(session) => session.hello(),
            Exchange::Waiting(start) => start.hello(),
        }
    }

    pub fn matches(&self, remote: &SessionHello) -> bool {
        match &self.exchange {
            Exchange::Ready(session) => session.remote_hello() == remote,
            Exchange::Waiting(start) => start.hello().session_id() == remote.session_id(),
        }
    }

    pub fn complete(mut self, remote: SessionHello, path: Path, now: Instant) -> Option<Self> {
        if let Exchange::Waiting(start) = self.exchange {
            self.exchange = Exchange::Ready(start.finish(remote)?);
            if self.path() == path {
                self.delays.handshake(self.started, now);
            }
        }
        Some(self)
    }

    fn expire_checks(&mut self, now: Instant) {
        self.candidates.retain(|check| now - check.since < TIMEOUT);
    }

    pub fn add_path(&mut self, path: Path, now: Instant) {
        self.expire_checks(now);
        if self.accepts(path) {
            return;
        }
        // 单桥和直连分别留位，较晚到达的 Hello 不能覆盖在途 Ping。
        let limit = if path.direct() { DIRECT_CHECKS } else { 1 };
        let used = self
            .candidates
            .iter()
            .filter(|check| !check.rebinding && check.path.direct() == path.direct())
            .count();
        if used < limit {
            self.candidates.push(PathCheck::new(path, now));
        }
    }

    pub fn announce(&mut self, path: Path, now: Instant, output: &mut Vec<Outbound>) {
        // 包括纠正旧 Hello。对端可直接回 Ping，所以发包前就必须登记路径。
        self.add_path(path, now);
        if self.accepts(path) {
            output.push(Outbound::new(
                path,
                Bytes::copy_from_slice(self.hello().packet()),
            ));
        }
    }

    pub fn retry(&mut self, now: Instant, output: &mut Vec<Outbound>) {
        self.expire_checks(now);
        let hello = Bytes::copy_from_slice(self.hello().packet());
        output.push(Outbound::new(self.path(), hello.clone()));
        for check in &self.candidates {
            output.push(Outbound::new(check.path, hello.clone()));
        }
    }

    pub fn ping(&mut self, now: Instant, output: &mut Vec<Outbound>) {
        self.expire_checks(now);
        let Exchange::Ready(session) = &mut self.exchange else {
            return;
        };
        self.primary.probe(session, now, output);
        for check in self.candidates.iter_mut().filter(|c| !c.rebinding) {
            check.probe(session, now, output);
        }
    }

    pub(super) fn retry_first_ping(
        &mut self,
        path: Path,
        now: Instant,
        output: &mut Vec<Outbound>,
    ) {
        // 补发会把首个请求移到 previous_ping。任意一份回复都能确认路径，
        // 未确认前再次收到对方的 Ping 也不重复补发。
        if self.path() == path
            && self.primary.previous_ping.is_none()
            && let Exchange::Ready(session) = &mut self.exchange
        {
            // 这个 Ping 说明响应方发出的 Session Hello 已经到达对端。
            self.delays.handshake(self.started, now);
            self.primary.send_ping(session, now, output);
        }
    }

    pub fn rtt(&self) -> Option<Duration> {
        let (sent, received) = self.sample?;
        Some((received - sent).max(Duration::from_millis(1)))
    }

    pub fn disconnect(&mut self) -> bool {
        // 上传探测不参与重新选路。失联后只能由常规路径确认恢复发送目标。
        self.primary.upload_ping = None;
        self.primary.missed_probe = None;
        self.delays = Delays::default();
        self.sample.take().is_some()
    }

    fn record(&mut self, sent: Instant, now: Instant, report: Option<Reception>) {
        // 常规心跳与上传探测独立发出，共享同一条路径的测量。迟到的旧回复不能覆盖新样本。
        if self.sample.is_some_and(|(latest, _)| sent < latest) {
            return;
        }
        // 较早的上传探测已不能更新测量。下次上传时也不能把它算成新近发生的丢包。
        if self.primary.upload_ping.is_some_and(|(_, at)| at < sent) {
            self.primary.upload_ping = None;
        }
        self.sample = Some((sent, now));
        let sent_ms = (sent - self.started).as_millis() as u32;
        self.delays
            .observe(now, sent_ms, self.rtt().unwrap(), report);
        self.last_rx = now;
    }

    pub fn voice_feedback<'a>(
        now: Instant,
        paths: impl Iterator<Item = &'a Self>,
    ) -> Option<VoiceFeedback> {
        Delays::feedback(paths.filter_map(|link| link.recent_delays(now)))
    }

    fn recent_delays(&self, now: Instant) -> Option<&Delays> {
        let (_, received) = self.sample?;
        // 从收到回复算起。已经测到排队时，多等一轮，免得拥塞丢掉下个回复就恢复满速。
        let interval = self.min_rtt()?.max(PING_INTERVAL);
        let keep = if self.delays.pressure >= VoicePressure::Queued {
            interval * 2
        } else {
            interval
        };
        (now - received <= keep + Duration::from_millis(180)).then_some(&self.delays)
    }

    pub(super) fn jitter(&self) -> Duration {
        self.delays.jitter()
    }

    pub fn extra_rtt(&self) -> Option<Duration> {
        Some(self.rtt()?.saturating_sub(self.min_rtt()?))
    }

    pub fn min_rtt(&self) -> Option<Duration> {
        self.delays.min_rtt()
    }

    // 听众静音时，发言者可能只能靠心跳确认回程。长路径要先给正常回复留出时间。
    pub fn needs_recheck(&self, now: Instant) -> bool {
        now - self.last_rx > PING_INTERVAL + PROBE_GRACE
            && self.rtt().is_some_and(|rtt| rtt < PING_INTERVAL)
    }

    pub fn recheck(&mut self, now: Instant, output: &mut Vec<Outbound>) {
        // 复用上传探测，避免同时发送两个探测，也不挤掉仍在途的常规心跳。
        if let Some(packet) = self.upload_probe(now, false, false).and_then(|p| p.packet) {
            output.push(Outbound::new(self.path(), packet));
        }
    }

    pub fn recent_probe_loss(&self, now: Instant) -> bool {
        self.primary
            .missed_probe
            .is_some_and(|at| now - at < Duration::from_secs(5))
            && self
                .extra_rtt()
                .is_some_and(|delay| delay <= Duration::from_millis(20))
    }

    pub fn upload_probe(
        &mut self,
        now: Instant,
        backlog: bool,
        call_file: bool,
    ) -> Option<UploadProbe> {
        let base_rtt = self.min_rtt()?;
        let mut delay = if call_file {
            self.delays.queued
        } else {
            self.rtt()?.saturating_sub(base_rtt)
        };
        // 短时丢失一个采样不应阻塞整秒。允许下一轮重测，但不替换常规心跳。
        if let Some((_, sent)) = self.primary.upload_ping {
            let waiting = (now - sent).saturating_sub(base_rtt);
            if waiting < PROBE_GRACE {
                return (waiting > Duration::from_millis(20)).then_some(UploadProbe {
                    packet: None,
                    delay: waiting,
                    base_rtt,
                });
            }
            // 文件还在等确认时，出口可以对照正文的确认时延。仅有视频时，避免孤立丢包引发反复降速。
            let repeated = self.primary.missed_probe.replace(now) == Some(sent);
            if repeated || backlog {
                // 通话期间，等候探测时已经用文件确认核对排队并在必要时暂停。
                // 超时只说明少了反馈。按实测积压或中等排队退让，不把等待重测的时间也算作排队。
                delay = if call_file {
                    delay.max(Duration::from_millis(26))
                } else {
                    waiting
                };
            }
        }
        let Exchange::Ready(session) = &mut self.exchange else {
            return None;
        };
        let (seq, packet) = session.ping()?;
        self.primary.upload_ping = Some((seq, now));
        Some(UploadProbe {
            packet: Some(packet.into()),
            delay,
            base_rtt,
        })
    }

    pub fn control(
        &mut self,
        path: Path,
        bytes: &[u8],
        now: Instant,
        feedback: Option<impl FnOnce() -> VoiceLoss>,
        output: &mut Vec<Outbound>,
    ) -> Option<Outcome> {
        let control = self.session()?.open_control(bytes)?;
        match control {
            Control::Ping { sequence } => {
                if self.check_rebinding(path, now, output) {
                    return Some(Outcome::Ignore);
                }
                let report = feedback.map(|loss| Reception {
                    elapsed_ms: (now - self.started).as_millis() as u32,
                    loss: loss(),
                });
                let pong = self.session()?.pong(sequence, report)?;
                output.push(Outbound::new(path, pong));
                if self.sample.is_some() && self.path() == path {
                    self.last_rx = now;
                }
                Some(Outcome::Ignore)
            }
            Control::Pong {
                ping_sequence,
                reception,
            } => self.confirm(
                path,
                ping_sequence,
                now,
                reception.filter(|_| feedback.is_some()),
            ),
            Control::Leave => (self.path() == path).then_some(Outcome::Leave),
        }
    }

    fn check_rebinding(&mut self, path: Path, now: Instant, output: &mut Vec<Outbound>) -> bool {
        if self.primary.path == path {
            return false;
        }
        // 只有 AEAD 和重放检查都通过的新源才能占用这一席。向新源发独立挑战，
        // 收到同一路径的匹配 Pong 前，继续使用原路径。
        if !self.accepts(path) {
            self.candidates.retain(|check| !check.rebinding);
            let mut check = PathCheck::new(path, now);
            check.rebinding = true;
            self.candidates.push(check);
        }
        let Some(check) = self
            .candidates
            .iter_mut()
            .find(|c| c.path == path && c.rebinding)
        else {
            return false;
        };
        let Exchange::Ready(session) = &mut self.exchange else {
            return false;
        };
        // 双端同时重绑时，两次挑战可能交错。已有 Ping 在途，就回复这次新的 Ping。
        check.probe(session, now, output)
    }

    fn confirm(
        &mut self,
        path: Path,
        seq: u64,
        now: Instant,
        report: Option<Reception>,
    ) -> Option<Outcome> {
        if self.path() == path
            && let Some((_, sent)) = self
                .primary
                .upload_ping
                .take_if(|(expected, _)| *expected == seq)
        {
            self.record(sent, now, report);
            // 发送反馈比界面所需的刷新频率高。下一次正常发布快照时再展示。
            return Some(Outcome::Ignore);
        }
        let sent = if self.path() == path {
            self.primary.confirm(seq)?
        } else {
            let index = self.candidates.iter().position(|c| c.path == path)?;
            let sent = self.candidates[index].confirm(seq)?;
            let candidate = self.candidates.swap_remove(index);
            if !self.prefer(&candidate, now - sent, now) {
                return Some(Outcome::Ignore);
            }
            self.disconnect();
            self.primary = candidate;
            sent
        };
        self.record(sent, now, report);
        Some(Outcome::Confirmed)
    }

    fn prefer(&self, check: &PathCheck, rtt: Duration, now: Instant) -> bool {
        let Some(current) = self.rtt() else {
            return true;
        };
        // 旧路径已经错过一个心跳时，已验证的 NAT 新映射无需再等到断线。
        let timeout = if check.rebinding {
            PING_INTERVAL
        } else {
            FAILOVER
        };
        if now - self.last_rx >= timeout {
            return true;
        }
        if self.path().direct() != check.path.direct() {
            return check.path.direct();
        }
        let margin = Duration::from_millis(5);
        if check.rebinding && rtt.abs_diff(current) < margin {
            // 双端可能先后验证了不同直连路径。延迟相近且双方仍有心跳时，
            // 跟随握手发起方，避免两端各自保留一条无法互收业务包的主路。
            return matches!(&self.exchange, Exchange::Ready(session)
                if session.remote_hello().peer_id() < session.hello().peer_id());
        }
        rtt + margin <= current
    }

    pub fn depends_on(&self, id: PeerId) -> bool {
        matches!(self.path(), Path::Bridge { via, .. } if via == id)
    }
}
