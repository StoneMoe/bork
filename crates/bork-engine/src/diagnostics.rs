use crate::{NetworkConfig, Stage};
use bork_core::room::Candidate;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

// 只传递类别和状态码。底层错误可能包含完整请求 URL 或服务端正文。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackerError {
    Http(u16),
    Timeout,
    Connection,
    Read,
    TooLarge,
    Redirect,
    RedirectLimit,
    Request,
    Closed,
    Response,
}

#[derive(Clone)]
pub struct TrackerStatus {
    pub peers: Result<Arc<[SocketAddr]>, TrackerError>,
    pub next: Instant,
}

#[derive(Clone, Copy)]
pub enum StunProbe {
    Waiting,
    Timeout,
    Success(Duration),
}

/// 仅在用户打开诊断时收集。Tracker 只提供站点名称，报告不持有邀请、设备路径或用户昵称。
#[derive(Default, Clone)]
pub struct Diagnostics {
    pub listen: Option<SocketAddr>,
    pub stage: Stage,
    pub local: Vec<SocketAddr>,
    pub interfaces: BTreeMap<SocketAddr, String>,
    pub remote: BTreeMap<SocketAddr, Candidate>,
    pub mapping_enabled: bool,
    pub mapping: Option<SocketAddr>,
    pub gateway_protocols: Option<Vec<&'static str>>,
    pub stun_enabled: bool,
    pub probes: BTreeMap<SocketAddr, StunProbe>,
    pub dns_errors: Vec<String>,
    pub stun: BTreeMap<SocketAddr, SocketAddr>, // STUN 服务器和返回的公网地址。
    pub tracker_enabled: bool,
    pub trackers: BTreeMap<(String, SocketAddr), TrackerStatus>,
    pub failures: Vec<&'static str>,
    pub dropped: u64,
    pub prediction_rounds: u64,
    pub prediction_packets: u64,
    pub audio_underruns: u64,
    pub audio_dropped: u64,
    pub audio_limited: u64,
    pub audio_missing_capture: u64,
    pub audio_dtx: u64,
    pub audio_send_expired: u64,
    pub video_send_expired: u64,
    pub playout: bork_media::PlayoutStats,
    pub connections: Vec<String>,
}

impl Diagnostics {
    pub(crate) fn new(config: &NetworkConfig) -> Self {
        Self {
            stun_enabled: !config.stun_servers.is_empty(),
            tracker_enabled: !config.tracker_urls.is_empty(),
            mapping_enabled: config.port_mapping,
            ..Default::default()
        }
    }

    /// 只在导出时读取日志，诊断页的定期刷新只需网络快照。
    pub fn report(&self) -> String {
        let mut report = format!(
            "{} {}\n{}",
            std::env::consts::OS,
            std::env::consts::ARCH,
            self.connection_report()
        );
        crate::logging::append_to(&mut report);
        report
    }

    fn connection_report(&self) -> String {
        let Some(listen) = self.listen else {
            return "Offline".into();
        };
        // 报告沿用公告摘要，详情只供设置页查看。
        let counts: BTreeMap<_, _> = self
            .trackers
            .iter()
            .map(|(key, status)| (key, status.peers.as_ref().ok().map(|p| p.len())))
            .collect();
        let mut text = format!(
            "UDP {listen}\nLocal {:?}\nSTUN enabled={} {:?}\nMapping enabled={} address={:?} gateway={:?}\nTracker enabled={} {:?}\nDiscovery errors {:?}\nDropped {}\nPredicted packets {}\nStage {:?}\nPort predictions {}",
            self.local,
            self.stun_enabled,
            self.stun,
            self.mapping_enabled,
            self.mapping,
            self.gateway_protocols,
            self.tracker_enabled,
            counts,
            self.failures,
            self.dropped,
            self.prediction_packets,
            self.stage,
            self.prediction_rounds
        );
        let _ = write!(text, "\n{}", self.media_report());
        // 多目标观测只能说明映射是否不同，无法据此判断 NAT 过滤策略。
        let v4: BTreeSet<_> = self.stun.values().filter(|addr| addr.is_ipv4()).collect();
        let exits: BTreeSet<_> = v4.iter().map(|addr| addr.ip()).collect();
        let registered: BTreeSet<_> = self
            .trackers
            .iter()
            .filter_map(|((_, addr), result)| result.peers.is_ok().then_some(*addr))
            .collect();
        let _ = write!(
            text,
            "\nSTUN IPv4 mappings={} exit_ips={}\nTracker registered_endpoints={}\nDiscovery remote_hints={}",
            v4.len(),
            exits.len(),
            registered.len(),
            self.remote.len()
        );
        for (address, hint) in &self.remote {
            let _ = write!(
                text,
                "\nHint {:?} {address} rounds={}",
                hint.source, hint.rounds
            );
        }
        for peer in &self.connections {
            let _ = write!(text, "\nPeer {peer}");
        }
        text
    }

    pub(crate) fn media_report(&self) -> String {
        format!(
            "Audio underruns={} capture_missing={} queue_drops={} peak_limited={} dtx_suppressed={}\nUDP expired_audio={} expired_video={}\nPlayout (concealment includes silence) {:?}",
            self.audio_underruns,
            self.audio_missing_capture,
            self.audio_dropped,
            self.audio_limited,
            self.audio_dtx,
            self.audio_send_expired,
            self.video_send_expired,
            self.playout
        )
    }
}
