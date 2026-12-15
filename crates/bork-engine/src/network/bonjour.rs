//! iOS 的普通应用不能直接收发 LAN 多播。Apple 平台统一让系统在 local. 域发布和浏览 Bork 服务。
use super::{Event, Events, Hint, Source};
use async_dnssd::{BrowseData, BrowseResult, BrowsedFlags, RegisterData, TxtRecord};
use futures_util::TryStreamExt;
use std::{io, net::IpAddr, time::Duration};
use tokio::time::timeout;

const SERVICE: &str = "_bork._udp";
const DOMAIN: &str = "local.";

pub(super) async fn discover(
    tag: [u8; 16],
    id: &str,
    port: u16,
    _local: &[IpAddr],
    events: &Events,
) -> io::Result<()> {
    let room = data_encoding::HEXLOWER.encode(&tag);
    let name = format!("bork-{id}");
    let mut txt = TxtRecord::new();
    for (key, value) in [("v", "1"), ("room", &room), ("hint", id)] {
        txt.set_value(key.as_bytes(), value.as_bytes())
            .expect("固定长度的 Bork TXT 记录");
    }
    let registration = RegisterData {
        name: Some(&name),
        domain: Some(DOMAIN),
        txt: txt.rdata(),
        ..Default::default()
    };
    let (_service, _) = async_dnssd::register_extended(SERVICE, port, registration)?.await?;
    let browse = BrowseData {
        domain: Some(DOMAIN),
        ..Default::default()
    };
    async_dnssd::browse_extended(SERVICE, browse)
        .try_for_each_concurrent(8, |peer| async {
            if peer.flags.contains(BrowsedFlags::ADD) && peer.service_name != name {
                // 一台设备离网或未响应不能中断其他成员的发现。
                let _ = timeout(Duration::from_secs(3), resolve(peer, &room, id, events)).await;
            }
            Ok(())
        })
        .await
}

async fn resolve(peer: BrowseResult, room: &str, id: &str, events: &Events) -> io::Result<()> {
    let Some(record) = peer.resolve().try_next().await? else {
        return Ok(());
    };
    let Some(txt) = TxtRecord::parse(&record.txt) else {
        return Ok(());
    };
    let field = |key| txt.get(key).flatten();
    if field(b"v") != Some(b"1")
        || field(b"room") != Some(room.as_bytes())
        || field(b"hint") == Some(id.as_bytes())
    {
        return Ok(());
    }
    let host = record.host_target.as_str();
    if !host.ends_with(".local.") {
        return Ok(());
    }
    for address in tokio::net::lookup_host((host, record.port)).await? {
        let hint = Hint {
            address,
            source: Source::Mdns,
            ttl: Duration::from_secs(120),
        };
        let _ = events.try_send(Event::Hint(hint));
    }
    Ok(())
}
