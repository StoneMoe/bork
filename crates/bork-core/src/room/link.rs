use super::{Path, PeerId};
use crate::protocol::{Control, Handshake, Session, SessionHello};
use bytes::Bytes;
use std::time::{Duration, Instant};

pub(super) const PING_INTERVAL: Duration = Duration::from_secs(1);
pub(super) const FAILOVER: Duration = Duration::from_millis(2500);
pub(super) const TIMEOUT: Duration = Duration::from_secs(8);
// 只限制同一会话中正在等回包的路径。其他地址仍可由发现任务再次发起握手。
const DIRECT_CHECKS: usize = 4;

struct PathCheck {
    path: Path,
    since: Instant,
    ping: Option<(u64, Instant)>,
    upload_ping: Option<(u64, Instant)>, // 仅用于已确认的主路径，不影响握手和故障切换的检查。
    min_rtt: Option<(Duration, Instant)>,
    rebinding: bool, // 只响应通过本会话认证的新源 Ping，不定时向该地址发包。
}

impl PathCheck {
    fn new(path: Path, now: Instant) -> Self {
        Self {
            path,
            since: now,
            ping: None,
            upload_ping: None,
            min_rtt: None,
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
        let Some((seq, packet)) = session.ping() else {
            return false;
        };
        self.ping = Some((seq, now));
        output.push(Outbound::new(self.path, packet));
        true
    }

    fn confirm(&mut self, seq: u64, now: Instant) -> Option<Duration> {
        let (_, sent) = self.ping.take_if(|(expected, _)| *expected == seq)?;
        Some(self.measure(sent, now))
    }

    fn measure(&mut self, sent: Instant, now: Instant) -> Duration {
        let rtt = (now - sent).max(Duration::from_millis(1));
        // 即使远端地址不变，运营商也可能切换路径。过时的基线不能一直压低速率。
        if self
            .min_rtt
            .is_none_or(|(best, at)| rtt <= best || now - at >= Duration::from_secs(10))
        {
            self.min_rtt = Some((rtt, now));
        }
        rtt
    }
}

pub(super) struct Outbound {
    pub path: Path,
    pub packet: Bytes,
    pub low: bool,
}

pub struct UploadProbe {
    pub packet: Option<Bytes>, // 前一个 Ping 已超出通常往返时间时，先退让，仍等原来的 Pong。
    pub extra_rtt: Duration,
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
    pub rtt: Option<Duration>,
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
            rtt: None,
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

    pub fn complete(mut self, remote: SessionHello) -> Option<Self> {
        if let Exchange::Waiting(start) = self.exchange {
            self.exchange = Exchange::Ready(start.finish(remote)?);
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

    pub fn extra_rtt(&self) -> Option<Duration> {
        Some(self.rtt?.saturating_sub(self.primary.min_rtt?.0))
    }

    pub fn upload_probe(&mut self, now: Instant) -> Option<UploadProbe> {
        let (best, _) = self.primary.min_rtt?;
        // 短时丢失一个采样不应阻塞整秒。允许下一轮重测，但不替换常规心跳。
        if let Some((_, sent)) = self.primary.upload_ping
            && now - sent < best + Duration::from_millis(120)
        {
            let extra_rtt = (now - sent).saturating_sub(best);
            return (extra_rtt > Duration::from_millis(20)).then_some(UploadProbe {
                packet: None,
                extra_rtt,
            });
        }
        let extra_rtt = self.extra_rtt()?;
        let Exchange::Ready(session) = &mut self.exchange else {
            return None;
        };
        let (seq, packet) = session.ping()?;
        self.primary.upload_ping = Some((seq, now));
        Some(UploadProbe {
            packet: Some(packet.into()),
            extra_rtt,
        })
    }

    pub fn control(
        &mut self,
        path: Path,
        bytes: &[u8],
        now: Instant,
        output: &mut Vec<Outbound>,
    ) -> Option<Outcome> {
        let control = self.session()?.open_control(bytes)?;
        match control {
            Control::Ping { sequence } => {
                if self.check_rebinding(path, now, output) {
                    return Some(Outcome::Ignore);
                }
                let pong = self.session()?.pong(sequence)?;
                output.push(Outbound::new(path, pong));
                if self.rtt.is_some() && self.path() == path {
                    self.last_rx = now;
                }
                Some(Outcome::Ignore)
            }
            Control::Pong { ping_sequence } => self.confirm(path, ping_sequence, now),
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

    fn confirm(&mut self, path: Path, seq: u64, now: Instant) -> Option<Outcome> {
        if self.path() == path
            && let Some((_, sent)) = self
                .primary
                .upload_ping
                .take_if(|(expected, _)| *expected == seq)
        {
            self.rtt = Some(self.primary.measure(sent, now));
            self.last_rx = now;
            // 发送反馈比界面所需的刷新频率高。下一次正常发布快照时再展示。
            return Some(Outcome::Ignore);
        }
        let rtt = if self.path() == path {
            self.primary.confirm(seq, now)?
        } else {
            let index = self.candidates.iter().position(|c| c.path == path)?;
            let measured = self.candidates[index].confirm(seq, now)?;
            let candidate = self.candidates.swap_remove(index);
            if !self.prefer(&candidate, measured, now) {
                return Some(Outcome::Ignore);
            }
            self.primary = candidate;
            measured
        };
        self.last_rx = now;
        self.rtt = Some(rtt);
        Some(Outcome::Confirmed)
    }

    fn prefer(&self, check: &PathCheck, rtt: Duration, now: Instant) -> bool {
        let Some(current) = self.rtt else {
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
