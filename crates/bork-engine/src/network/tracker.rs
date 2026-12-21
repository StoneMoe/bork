use super::{Event, Events, public};
use crate::{PeerId, TrackerError, TrackerStatus};
use bendy::decoding::{Decoder, Object};
use hkdf::Hkdf;
use reqwest::{Client, Url};
use sha2::Sha256;
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Semaphore, watch};

// 与自带 Tracker 的单房间容量一致。域名需额外 DNS 查询，单独限制。
const LIMIT: usize = 500;
const DNS_LIMIT: usize = 50;
const BODY_LIMIT: usize = 64 * 1024;

#[cfg(test)]
#[test]
fn tracker_hints_exclude_private_and_duplicates_but_keep_distinct_ports() {
    let mut data = b"d8:intervali15e5:peers30:".to_vec();
    for address in [
        [10, 0, 0, 1, 1, 1],
        [100, 74, 1, 1, 1, 1],
        [203, 0, 113, 1, 2, 2],
        [203, 0, 113, 1, 2, 2],
        [203, 0, 113, 1, 2, 3],
    ] {
        data.extend_from_slice(&address);
    }
    data.push(b'e');
    let reply = Response::decode(&data).unwrap();
    assert_eq!(
        reply.peers,
        [
            SocketAddr::from(([203, 0, 113, 1], 514)),
            SocketAddr::from(([203, 0, 113, 1], 515))
        ]
    );
}
#[cfg(test)]
#[tokio::test]
async fn a_full_dual_stack_response_is_delivered_as_one_event() {
    let mut data = b"d8:intervali300e5:peers2994:".to_vec();
    for port in 3000_u16..3499 {
        data.extend_from_slice(&[203, 0, 113, 1]);
        data.extend_from_slice(&port.to_be_bytes());
    }
    data.extend_from_slice(b"6:peers618:");
    let last = "2001:db8::1".parse::<Ipv6Addr>().unwrap();
    data.extend_from_slice(&last.octets());
    data.extend_from_slice(&3500_u16.to_be_bytes());
    data.push(b'e');
    let reply = Response::decode(&data).unwrap();
    let tracker = Tracker::new(
        "https://tracker.example/announce".parse().unwrap(),
        [1; 20],
        PeerId::from_bytes([2; 16]).unwrap(),
    )
    .unwrap();
    let local = SocketAddr::from(([203, 0, 113, 1], 3501));
    let url = tracker.request(local, "started").unwrap();
    assert!(url.query_pairs().any(|(k, v)| k == "numwant" && v == "500"));
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    tracker.publish(local, reply, &tx, 1).await;
    let Event::Tracker(
        _,
        _,
        TrackerStatus {
            peers: Ok(peers), ..
        },
    ) = rx.try_recv().unwrap()
    else {
        panic!("未提交 Tracker 候选");
    };
    assert_eq!(peers.len(), 500);
    assert_eq!(peers.last(), Some(&SocketAddr::from((last, 3500))));
}

const RESERVED: &[&str] = &[
    "info_hash",
    "peer_id",
    "port",
    "ip",
    "uploaded",
    "downloaded",
    "left",
    "key",
    "compact",
    "numwant",
    "nonce",
    "event",
];

fn permitted(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.port() != Some(0)
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

pub(crate) fn valid_url(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    raw.len() <= 2048
        && permitted(&url)
        && !url
            .query_pairs()
            .any(|(k, _)| RESERVED.contains(&k.as_ref()))
}

pub(super) struct Tracker {
    url: Url,
    hash: [u8; 20],
    id: PeerId,
    client: Client,
    slots: Semaphore,
}

impl Tracker {
    pub fn new(url: Url, hash: [u8; 20], id: PeerId) -> Option<Arc<Self>> {
        let client = Client::builder()
            .user_agent("Bork/RIIR")
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .ok()?;
        Some(Arc::new(Self {
            url,
            hash,
            id,
            client,
            slots: Semaphore::new(6),
        }))
    }

    // 日志和诊断不包含 Tracker 路径、查询参数和服务端返回的错误正文。
    pub fn display(&self) -> String {
        self.url.origin().ascii_serialization()
    }

    fn registration(&self) -> [u8; 24] {
        let mut pairs: Vec<_> = self.url.query_pairs().collect();
        pairs.sort_by(|a, b| a.0.cmp(&b.0));
        let mut scope = self.url.clone();
        scope.set_query(None);
        if !pairs.is_empty() {
            scope.query_pairs_mut().extend_pairs(pairs);
        }
        let info = format!("bork/tracker-registration/v2\0{scope}");
        let mut result = [0; 24];
        Hkdf::<Sha256>::new(Some(&self.hash), self.id.as_bytes())
            .expand(info.as_bytes(), &mut result)
            .expect("24 字节的 Tracker 注册信息");
        result
    }

    fn request(&self, candidate: SocketAddr, event: &str) -> Option<Url> {
        let reg = self.registration();
        let key = u32::from_be_bytes(reg[20..].try_into().ok()?).max(1);
        let nonce = getrandom::u64().ok()?;
        let mut url = self.url.clone();
        let mut query = url.query().unwrap_or_default().to_owned();
        if !query.is_empty() {
            query.push('&');
        }
        // 表单编码器把输入当作 UTF-8，两个固定长度的二进制字段必须逐字节转义。
        query.push_str("info_hash=");
        binary(&mut query, &self.hash);
        query.push_str("&peer_id=");
        binary(&mut query, &reg[..20]);
        url.set_query(Some(&query));
        let mut params = url.query_pairs_mut();
        params
            .append_pair("port", &candidate.port().to_string())
            .append_pair("uploaded", "0")
            .append_pair("downloaded", "0")
            .append_pair("left", "0")
            .append_pair("key", &key.to_string())
            .append_pair("compact", "1")
            .append_pair("numwant", &LIMIT.to_string())
            .append_pair("nonce", &nonce.to_string());
        if !event.is_empty() {
            params.append_pair("event", event);
        }
        if !candidate.ip().is_unspecified() {
            params.append_pair("ip", &candidate.ip().to_string());
        }
        drop(params);
        (url.as_str().len() <= 4096).then_some(url)
    }

    async fn announce(&self, addr: SocketAddr, event: &str) -> Result<Response, TrackerError> {
        let _slot = self
            .slots
            .acquire()
            .await
            .map_err(|_| TrackerError::Closed)?;
        let url = self.request(addr, event).ok_or(TrackerError::Request)?;
        let mut res = fetch(&self.client, url).await?;
        let mut bytes = vec![];
        while let Some(chunk) = res.chunk().await.map_err(|_| TrackerError::Read)? {
            if bytes.len() + chunk.len() > BODY_LIMIT {
                return Err(TrackerError::TooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        let mut reply = Response::decode(&bytes).ok_or(TrackerError::Response)?;
        reply.resolve().await;
        Ok(reply)
    }

    pub async fn run(
        self: Arc<Self>,
        addr: SocketAddr,
        mut candidates: watch::Receiver<BTreeSet<SocketAddr>>,
        tx: Events,
    ) {
        let mut successes = 0;
        let mut backoff = 5;
        loop {
            let event = if successes == 0 { "started" } else { "" };
            let delay = tokio::select! {
                _ = removed(&mut candidates, addr) => break,
                response = self.announce(addr, event) => {
                    match response {
                        Ok(reply) => {
                            successes += 1;
                            backoff = 5;
                            self.publish(addr, reply, &tx, successes).await
                        }
                        Err(error) => {
                            self.notify(addr, Err(error), backoff, &tx).await;
                            let delay = backoff;
                            backoff = (backoff * 2).min(300);
                            delay
                        }
                    }
                }
            };
            tokio::select! {
                _ = removed(&mut candidates, addr) => break,
                _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
            }
        }
        if successes > 0 {
            let _ =
                tokio::time::timeout(Duration::from_secs(3), self.announce(addr, "stopped")).await;
        }
    }

    async fn publish(
        &self,
        addr: SocketAddr,
        reply: Response,
        tx: &Events,
        successes: usize,
    ) -> u64 {
        let interval = if successes <= 3 {
            5
        } else {
            reply.interval.clamp(5, 30)
        };
        // 同一响应只占一个事件。队列满时由公告任务等待，避免丢掉后部的可达端点。
        self.notify(addr, Ok(reply.peers.into()), interval, tx)
            .await;
        interval
    }

    async fn notify(
        &self,
        addr: SocketAddr,
        peers: Result<Arc<[SocketAddr]>, TrackerError>,
        delay: u64,
        tx: &Events,
    ) {
        let next = std::time::Instant::now() + Duration::from_secs(delay);
        let _ = tx
            .send(Event::Tracker(
                self.display(),
                addr,
                TrackerStatus { peers, next },
            ))
            .await;
    }
}

async fn removed(rx: &mut watch::Receiver<BTreeSet<SocketAddr>>, addr: SocketAddr) {
    while rx.borrow_and_update().contains(&addr) {
        if rx.changed().await.is_err() {
            break;
        }
    }
}

fn binary(out: &mut String, bytes: &[u8]) {
    use std::fmt::Write;
    for b in bytes {
        write!(out, "%{b:02X}").unwrap();
    }
}

async fn fetch(client: &Client, original: Url) -> Result<reqwest::Response, TrackerError> {
    let mut url = original.clone();
    for _ in 0..=3 {
        let response = client
            .get(url.clone())
            .header("Cache-Control", "no-store")
            .send()
            .await
            .map_err(|err| {
                if err.is_timeout() {
                    TrackerError::Timeout
                } else {
                    TrackerError::Connection
                }
            })?;
        if response.status().is_success() {
            return Ok(response);
        }
        if !response.status().is_redirection() {
            return Err(TrackerError::Http(response.status().as_u16()));
        }
        let location = response
            .headers()
            .get("location")
            .ok_or(TrackerError::Redirect)?
            .to_str()
            .map_err(|_| TrackerError::Redirect)?;
        url = url.join(location).map_err(|_| TrackerError::Redirect)?;
        if !permitted(&url) || url.host() != original.host() {
            return Err(TrackerError::Redirect);
        }
        if original.scheme() == "https" && url.scheme() != "https" {
            return Err(TrackerError::Redirect);
        }
        if url.query().is_some() && url.query() != original.query() {
            return Err(TrackerError::Redirect);
        }
        url.set_query(original.query());
        if url.as_str().len() > 4096 {
            return Err(TrackerError::Redirect);
        }
    }
    Err(TrackerError::RedirectLimit)
}

#[derive(Default)]
struct Response {
    interval: u64,
    peers: Vec<SocketAddr>,
    names: Vec<(String, u16)>,
}

impl Response {
    fn decode(body: &[u8]) -> Option<Self> {
        let mut response = Self::default();
        let mut decoder = Decoder::new(body).with_max_depth(8);
        let mut dict = decoder.next_object().ok()??.try_into_dictionary().ok()?;
        while let Some((key, value)) = dict.next_pair().ok()? {
            match key {
                b"failure reason" => return None,
                b"interval" => {
                    response.interval = value.try_into_integer().ok()?.parse::<u32>().ok()?.into()
                }
                b"peers" => response.read_peers(value)?,
                b"peers6" => response.compact(value.try_into_bytes().ok()?, 18)?,
                _ => {}
            }
        }
        drop(dict);
        if response.interval == 0 || decoder.next_object().ok()?.is_some() {
            return None;
        }
        Some(response)
    }

    fn add(&mut self, addr: SocketAddr) {
        if self.peers.len() < LIMIT && public(addr) && !self.peers.contains(&addr) {
            self.peers.push(addr);
        }
    }

    fn compact(&mut self, bytes: &[u8], stride: usize) -> Option<()> {
        if !bytes.len().is_multiple_of(stride) {
            return None;
        }
        for entry in bytes.chunks_exact(stride) {
            let (raw, port) = entry.split_last_chunk::<2>()?;
            let ip: IpAddr = match raw.len() {
                4 => Ipv4Addr::from(<[u8; 4]>::try_from(raw).ok()?).into(),
                _ => Ipv6Addr::from(<[u8; 16]>::try_from(raw).ok()?).to_canonical(),
            };
            self.add(SocketAddr::new(ip, u16::from_be_bytes(*port)));
            if self.peers.len() == LIMIT {
                break;
            }
        }
        Some(())
    }

    fn read_peers(&mut self, value: Object<'_, '_>) -> Option<()> {
        if let Object::Bytes(bytes) = value {
            return self.compact(bytes, 6);
        }
        let mut list = value.try_into_list().ok()?;
        while let Some(peer) = list.next_object().ok()? {
            let (host, port) = listed_peer(peer)?;
            if let Ok(ip) = host.parse::<IpAddr>() {
                self.add(SocketAddr::new(ip.to_canonical(), port));
            } else if self.names.len() < DNS_LIMIT {
                self.names.push((host, port));
            }
        }
        Some(())
    }

    async fn resolve(&mut self) {
        for (host, port) in std::mem::take(&mut self.names) {
            if self.peers.len() >= LIMIT {
                break;
            }
            let lookup = tokio::net::lookup_host((host.as_str(), port));
            if let Ok(Ok(addrs)) = tokio::time::timeout(Duration::from_millis(400), lookup).await {
                for addr in addrs.take(8) {
                    self.add(addr);
                }
            }
        }
    }
}

fn listed_peer(value: Object<'_, '_>) -> Option<(String, u16)> {
    let mut fields = value.try_into_dictionary().ok()?;
    let mut host = None;
    let mut port = None;
    while let Some((key, value)) = fields.next_pair().ok()? {
        match key {
            b"ip" => {
                host = Some(
                    str::from_utf8(value.try_into_bytes().ok()?)
                        .ok()?
                        .to_owned(),
                )
            }
            b"port" => port = value.try_into_integer().ok()?.parse::<u16>().ok(),
            _ => {}
        }
    }
    Some((
        host.filter(|s| (1..=253).contains(&s.len()))?,
        port.filter(|&p| p != 0)?,
    ))
}
