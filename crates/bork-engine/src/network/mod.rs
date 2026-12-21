mod endpoint;
mod local;
#[cfg_attr(target_vendor = "apple", path = "bonjour.rs")]
mod mdns;
mod stun;
pub(crate) mod tracker;
mod tunnel;
pub use tunnel::public_route_uses_tunnel;

use crate::{NetworkConfig, PeerId};
use bork_core::{
    protocol::RoomKeys,
    room::{Delivery, Hint, Input, Source, public_endpoint as public},
};
use reqwest::Url;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

use endpoint::Endpoint;

type Events = mpsc::Sender<Event>;

enum Event {
    Hint(Hint),
    Binding(SocketAddr, stun::Attempt),
    Interfaces(BTreeMap<SocketAddr, String>),
    StunDns(usize, bool),
    Mapped(Option<SocketAddr>),
    Gateway(portmapper::ProbeOutput),
    Tracker(String, SocketAddr, crate::TrackerStatus),
    Unavailable(&'static str),
}

pub(crate) enum Incoming {
    Packet(SocketAddr, usize),
    Discovery(Input<'static>),
    Status,
    Sent,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Discovering,
    Stun,
    ContactingTracker,
    Tracker,
    TrackerFailed,
    Punching,
    Connected,
}

pub(crate) struct Network {
    pub endpoint: Endpoint,
    local: BTreeMap<SocketAddr, String>,
    stun: stun::Bindings,
    stun_servers: Vec<String>,
    pub via_tunnel: bool, // 仅记录入房时的公网出口，诊断页单独检查。
    mapping: Option<SocketAddr>,
    gateway: Option<portmapper::ProbeOutput>,
    trackers: Vec<Arc<tracker::Tracker>>,
    status: BTreeMap<(String, SocketAddr), crate::TrackerStatus>,
    failures: Vec<&'static str>,
    tag: [u8; 16],
    local_id: String,
    local_tasks: JoinSet<()>,
    announcements: watch::Sender<BTreeSet<SocketAddr>>,
    rx: mpsc::Receiver<Event>,
    tx: Events,
    tasks: JoinSet<()>,
    registrations: JoinSet<()>,
    stun_refresh: Option<tokio::time::Interval>,
    check_stun: bool,
    gateway_network: Option<watch::Sender<Vec<SocketAddr>>>,
}

fn local_addresses(
    bound: SocketAddr,
    interfaces: Vec<if_addrs::Interface>,
) -> BTreeMap<SocketAddr, String> {
    if !bound.ip().is_unspecified() {
        if bound.ip().is_loopback() || cfg!(target_vendor = "apple") {
            return BTreeMap::from([(bound, String::new())]);
        }
        // 指定地址消失时停止发布，恢复后重新加入多播组。
        return interfaces
            .into_iter()
            .filter(|interface| interface.ip().to_canonical() == bound.ip().to_canonical())
            .map(|interface| (bound, interface.name))
            .collect();
    }
    interfaces
        .into_iter()
        .filter_map(|interface| {
            let ip = interface.ip().to_canonical();
            (ip.is_ipv4() || bound.is_ipv6())
                .then(|| (SocketAddr::new(ip, bound.port()), interface.name))
        })
        .collect()
}

async fn watch_interfaces(bound: SocketAddr, tx: Events) {
    if cfg!(target_vendor = "apple") && !bound.ip().is_unspecified() {
        return;
    }
    loop {
        tokio::time::sleep(Duration::from_secs(10)).await;
        let scan =
            move || if_addrs::get_if_addrs().map(|interfaces| local_addresses(bound, interfaces));
        if let Ok(Ok(addrs)) = tokio::task::spawn_blocking(scan).await
            && tx.send(Event::Interfaces(addrs)).await.is_err()
        {
            break;
        }
    }
}

fn public_candidates(addrs: Vec<SocketAddr>) -> BTreeSet<SocketAddr> {
    addrs.into_iter().filter(|addr| public(*addr)).collect()
}

#[cfg(test)]
#[test]
fn announce_keeps_all_distinct_public_ports_and_ipv6_interfaces() {
    let ports = (3000..3005).map(|port| SocketAddr::from(([203, 0, 113, 5], port)));
    let interfaces = (1..=3).map(|n| SocketAddr::from(([0x2001, 0xdb8, 0, 0, 0, 0, 0, n], 3000)));
    let expected: BTreeSet<_> = ports.chain(interfaces).collect();
    let mut candidates: Vec<_> = expected.iter().copied().collect();
    candidates.extend([
        ([203, 0, 113, 5], 3000).into(),
        ([100, 64, 0, 1], 3000).into(),
        ([10, 0, 0, 1], 3000).into(),
        "[fd00::1]:3000".parse::<SocketAddr>().unwrap(),
    ]);
    assert_eq!(public_candidates(candidates), expected);
}

impl Network {
    pub fn start(config: &NetworkConfig, keys: &RoomKeys, id: PeerId) -> io::Result<Self> {
        let endpoint = Endpoint::bind(config.udp_listen)?;
        let addr = endpoint.addr;
        let (tx, rx) = mpsc::channel(256);
        let local_only = addr.ip().is_loopback();
        let interfaces = if local_only {
            Vec::new()
        } else {
            if_addrs::get_if_addrs().unwrap_or_default()
        };
        let check_stun = !local_only && !config.stun_servers.is_empty();
        let mut network = Self {
            endpoint,
            via_tunnel: !local_only && tunnel::check(&interfaces) == Some(true),
            local: local_addresses(addr, interfaces),
            stun: Default::default(),
            stun_servers: config.stun_servers.clone(),
            mapping: None,
            gateway: None,
            trackers: vec![],
            status: BTreeMap::new(),
            failures: vec![],
            tag: keys.room_tag,
            local_id: format!("{:016x}", getrandom::u64().map_err(io::Error::other)?),
            local_tasks: JoinSet::new(),
            announcements: watch::channel(BTreeSet::new()).0,
            tx,
            rx,
            tasks: JoinSet::new(),
            registrations: JoinSet::new(),
            stun_refresh: check_stun.then(|| {
                tokio::time::interval_at(
                    tokio::time::Instant::now() + Duration::from_secs(5),
                    stun::PERIOD,
                )
            }),
            check_stun,
            gateway_network: None,
        };
        network.discover_interfaces();
        if !local_only {
            network.discover_public(config, keys.tracker_hash, id);
            network.update_trackers();
        }
        tracing::info!(
            addresses = network.local.len(),
            stun = network.check_stun,
            trackers = network.trackers.len(),
            mapping = network.gateway_network.is_some(),
            "启动网络发现"
        );
        Ok(network)
    }

    fn discover_interfaces(&mut self) {
        self.local_tasks = JoinSet::new();
        let tag = self.tag;
        let id = self.local_id.clone();
        let addr = self.endpoint.addr;
        if !addr.ip().is_loopback() {
            for (index, server) in self.stun_servers.iter().enumerate() {
                self.local_tasks.spawn(stun::discover(
                    index,
                    server.clone(),
                    addr,
                    self.tx.clone(),
                ));
            }
        }
        let ips: Vec<_> = self
            .local
            .keys()
            .map(SocketAddr::ip)
            .filter(|ip| !ip.is_loopback())
            .collect();
        let tx = self.tx.clone();
        if !ips.is_empty() {
            let (id, ips, tx) = (id.clone(), ips.clone(), tx.clone());
            self.local_tasks.spawn(async move {
                loop {
                    let _ = mdns::discover(tag, &id, addr.port(), &ips, &tx).await;
                    let _ = tx.send(Event::Unavailable("mDNS")).await;
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            });
        }
        #[cfg(any(test, target_os = "ios"))]
        if !addr.ip().is_loopback() {
            return;
        }
        self.local_tasks.spawn(async move {
            loop {
                let _ = local::same_host(tag, &id, addr, &ips, &tx).await;
                let _ = tx.send(Event::Unavailable("local")).await;
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });
    }

    fn discover_public(&mut self, config: &NetworkConfig, hash: [u8; 20], id: PeerId) {
        let addr = self.endpoint.addr;
        self.tasks.spawn(watch_interfaces(addr, self.tx.clone()));
        self.trackers = config
            .tracker_urls
            .iter()
            .filter_map(|raw| tracker::Tracker::new(Url::parse(raw).ok()?, hash, id))
            .collect();
        if config.port_mapping {
            let (tx, rx) = watch::channel(self.lan_ipv4());
            self.gateway_network = Some(tx);
            self.registrations
                .spawn(manage_gateway(addr.port(), self.tx.clone(), rx));
        }
    }

    fn lan_ipv4(&self) -> Vec<SocketAddr> {
        self.local
            .keys()
            .copied()
            .filter(|a| a.is_ipv4() && !a.ip().is_loopback())
            .collect()
    }

    pub fn addresses(&self) -> Vec<SocketAddr> {
        self.mapping
            .into_iter()
            .chain(self.stun.mapped.values().map(|mapping| mapping.address))
            .chain(self.local.keys().copied())
            .collect()
    }

    fn candidates(&self) -> BTreeSet<SocketAddr> {
        let mut result = public_candidates(self.addresses());
        // 先等 STUN。过早拿 HTTP 出口和本地 UDP 端口拼接会注册一条猜测的映射。
        if result.is_empty() && !self.check_stun {
            result.insert(SocketAddr::from(([0, 0, 0, 0], self.endpoint.addr.port())));
        }
        result
    }

    fn update_trackers(&mut self) {
        while self.registrations.try_join_next().is_some() {}
        if self.trackers.is_empty() {
            return;
        }
        let candidates = self.candidates();
        if *self.announcements.borrow() == candidates {
            return;
        }
        let old = self.announcements.send_replace(candidates.clone());
        self.status.retain(|(_, addr), _| candidates.contains(addr));
        for &candidate in candidates.difference(&old) {
            for tracker in &self.trackers {
                self.registrations.spawn(tracker.clone().run(
                    candidate,
                    self.announcements.subscribe(),
                    self.tx.clone(),
                ));
            }
        }
    }

    pub fn shutdown(&mut self, closing: &mut JoinSet<()>) {
        self.local_tasks.abort_all();
        self.tasks.abort_all();
        self.rx.close();
        self.announcements.send_replace(BTreeSet::new());
        let mut jobs = std::mem::take(&mut self.registrations);
        if jobs.is_empty() {
            return;
        }
        // 离房时先停止使用旧端点，后台撤销映射和公告。退出进程前统一等待。
        while closing.try_join_next().is_some() {}
        closing.spawn(async move { while jobs.join_next().await.is_some() {} });
    }

    pub fn stage(&self, connected: bool, has_hints: bool) -> Stage {
        if connected {
            return Stage::Connected;
        }
        if has_hints {
            return Stage::Punching;
        }
        if self.check_stun && self.stun.mapped.is_empty() && self.status.is_empty() {
            return Stage::Stun;
        }
        match self.status.is_empty() {
            true if self.trackers.is_empty() => Stage::Discovering,
            true => Stage::ContactingTracker,
            false if self.status.values().any(|s| s.peers.is_ok()) => Stage::Tracker,
            false => Stage::TrackerFailed,
        }
    }

    pub fn describe(&self, report: &mut crate::Diagnostics) {
        report.listen = Some(self.endpoint.addr);
        report.interfaces = self.local.clone();
        report.local = self.addresses();
        report.local.sort_unstable();
        report.local.dedup();
        report.mapping_enabled = self.gateway_network.is_some();
        report.mapping = self.mapping;
        report.gateway_protocols = self.gateway.as_ref().map(|g| {
            [("PCP", g.pcp), ("NAT-PMP", g.nat_pmp), ("UPnP", g.upnp)]
                .into_iter()
                .filter_map(|(name, yes)| yes.then_some(name))
                .collect()
        });
        report.probes = self.stun.probes();
        report.dns_errors = self
            .stun
            .dns_errors
            .iter()
            .map(|&i| self.stun_servers[i].clone())
            .collect();
        report.stun = self
            .stun
            .mapped
            .iter()
            .map(|(&server, mapping)| (server, mapping.address))
            .collect();
        report.trackers = self.status.clone();
        report.failures = self.failures.clone();
        report.dropped = self.endpoint.dropped;
        report.prediction_packets = self.endpoint.predictions;
    }

    pub async fn wait(&mut self, buf: &mut [u8]) -> io::Result<Incoming> {
        let endpoint = &mut self.endpoint;
        tokio::select! {
            msg = endpoint.socket.recv_from(buf) => self.received(msg, buf),
            ready = endpoint.writable(), if endpoint.pending() => {
                ready?;
                endpoint.flush();
                Ok(Incoming::Sent)
            }
            Some(event) = self.rx.recv() => Ok(self.handle(event)),
            Some(_) = async { Some(self.stun_refresh.as_mut()?.tick().await) } => {
                if self.stun.expire() {
                    tracing::info!(remaining = self.stun.mapped.len(), "STUN 映射过期");
                    return Ok(self.addresses_changed());
                }
                if self.check_stun {
                    self.check_stun=false;
                    if self.stun.mapped.is_empty() {
                        tracing::warn!("首次 STUN 探测未取得公网端点");
                    }
                    self.update_trackers();
                    return Ok(Incoming::Status);
                }
                Ok(Incoming::Sent)
            }
        }
    }

    fn received(
        &mut self,
        msg: io::Result<(usize, SocketAddr)>,
        buf: &[u8],
    ) -> io::Result<Incoming> {
        let (n, addr) = match msg {
            Ok(item) => item,
            Err(err)
                if err.kind() == io::ErrorKind::ConnectionReset
                    || err.raw_os_error() == Some(10040) =>
            {
                return Ok(Incoming::Sent);
            }
            Err(err) => return Err(err),
        };
        let addr = SocketAddr::new(addr.ip().to_canonical(), addr.port());
        if buf[..n].starts_with(b"BRK3") {
            return Ok(Incoming::Packet(addr, n));
        }
        if self.stun.accept(addr, &buf[..n]) {
            tracing::info!(server = %addr, mapped = %self.stun.mapped[&addr].address, "STUN 映射变化");
            return Ok(self.addresses_changed());
        }
        Ok(Incoming::Sent)
    }

    fn handle(&mut self, event: Event) -> Incoming {
        match event {
            Event::Hint(hint) => return Incoming::Discovery(Input::Hint(hint)),
            Event::StunDns(server, ok) => {
                if ok {
                    self.stun.dns_errors.remove(&server);
                } else {
                    self.stun.dns_errors.insert(server);
                }
                return Incoming::Sent;
            }
            Event::Binding(addr, attempt) => {
                if let Some(packet) = self.stun.request(addr, attempt) {
                    self.endpoint.enqueue(addr, packet, Delivery::Control);
                }
                return Incoming::Sent;
            }
            Event::Interfaces(addrs) => {
                if self.local == addrs {
                    return Incoming::Sent;
                }
                tracing::info!(addresses = addrs.len(), "本机地址变化，重新发现");
                self.local = addrs;
                self.discover_interfaces();
                if let Some(network) = &self.gateway_network {
                    let ipv4 = self.lan_ipv4();
                    if *network.borrow() != ipv4 {
                        self.gateway = None;
                        self.mapping = None;
                        network.send_replace(ipv4);
                    }
                }
                return self.addresses_changed();
            }
            Event::Mapped(addr) => {
                if self.mapping != addr {
                    tracing::info!(mapped = ?addr, "网关映射变化");
                }
                self.mapping = addr;
                return self.addresses_changed();
            }
            Event::Tracker(provider, addr, status) => {
                if !self.announcements.borrow().contains(&addr) {
                    return Incoming::Sent;
                }
                let key = (provider, addr);
                let result = status.peers.as_ref().map(|p| p.len());
                if self
                    .status
                    .get(&key)
                    .map(|s| s.peers.as_ref().map(|p| p.len()))
                    != Some(result)
                {
                    tracing::info!(tracker = %key.0, endpoint = %addr, peers = ?result, "Tracker 公告结果");
                }
                let peers = status.peers.clone();
                self.status.insert(key, status);
                if let Ok(peers) = peers
                    && !peers.is_empty()
                {
                    return Incoming::Discovery(Input::Tracker(peers.to_vec()));
                }
            }
            Event::Gateway(probe) => {
                tracing::info!(
                    pcp = probe.pcp,
                    nat_pmp = probe.nat_pmp,
                    upnp = probe.upnp,
                    "网关协议探测结果"
                );
                self.gateway = Some(probe);
            }
            Event::Unavailable(service) => {
                if !self.failures.contains(&service) {
                    tracing::warn!(service, "网络发现服务不可用");
                    self.failures.push(service);
                }
            }
        }
        Incoming::Status
    }

    fn addresses_changed(&mut self) -> Incoming {
        self.update_trackers();
        Incoming::Discovery(Input::Addresses(self.addresses()))
    }
}

async fn manage_gateway(port: u16, tx: Events, mut interfaces: watch::Receiver<Vec<SocketAddr>>) {
    // IPv6 临时地址变化不影响 IPv4 网关。切换 IPv4 网络时先释放原租约。
    loop {
        let available = !interfaces.borrow_and_update().is_empty();
        if available {
            map_port(port, &tx, interfaces.clone()).await;
        }
        tokio::select! {
            _ = tx.closed() => break,
            changed = interfaces.changed() => if changed.is_err() { break; },
        }
    }
}

async fn map_port(port: u16, tx: &Events, mut interfaces: watch::Receiver<Vec<SocketAddr>>) {
    // iOS 的 UPnP 发现需要额外的多播授权。保留可用的单播网关协议。
    let client = portmapper::Client::new(portmapper::Config {
        enable_upnp: !cfg!(target_os = "ios"),
        ..Default::default()
    });
    let mut mapped = client.watch_external_address();
    client.update_local_port(port.try_into().expect("UDP 已绑定非零端口"));
    let mut probe = client.probe();
    let mut probing = true;
    let mut retry = tokio::time::interval(Duration::from_secs(60));
    loop {
        tokio::select! {
            _ = tx.closed() => break,
            _ = interfaces.changed() => break,
            result=&mut probe, if probing => {
                probing=false;
                let event=match result {
                    Ok(Ok(report))=>Event::Gateway(report),
                    _=>Event::Unavailable("gateway"),
                };
                let _=tx.send(event).await;
            }
            _ = retry.tick() => client.procure_mapping(),
            changed = mapped.changed() => {
                if changed.is_err() { break; }
                let address = mapped.borrow_and_update().map(SocketAddr::V4);
                if tx.send(Event::Mapped(address)).await.is_err() { break; }
            }
        }
    }
    let active = mapped.borrow().is_some();
    client.deactivate();
    if active {
        let _ = tokio::time::timeout(Duration::from_secs(1), mapped.changed()).await;
    }
}
