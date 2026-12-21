use super::{Event, Events, Hint, Source};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

const SERVICE: &str = "_bork._udp.local.";

struct Daemon(ServiceDaemon);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.shutdown();
    }
}

pub(super) async fn discover(
    tag: [u8; 16],
    id: &str,
    port: u16,
    local: &[IpAddr],
    events: &Events,
) -> Result<(), mdns_sd::Error> {
    let daemon = Daemon(ServiceDaemon::new()?);
    // Bork 在监听地址变化时重建发布和浏览，无需守护线程重复枚举网卡。
    daemon.0.set_ip_check_interval(0)?;
    let name = format!("bork-{id}");
    let host = format!("{name}.local.");
    let room = data_encoding::HEXLOWER.encode(&tag);
    let properties = [("v", "1"), ("room", room.as_str()), ("hint", id)];
    let info = ServiceInfo::new(SERVICE, &name, &host, local, port, &properties[..])?;
    daemon.0.register(info)?;
    let browse = daemon.0.browse(SERVICE)?;
    while let Ok(event) = browse.recv_async().await {
        let ServiceEvent::ServiceResolved(info) = event else {
            continue;
        };
        if info.get_property_val_str("room") != Some(room.as_str())
            || info.get_property_val_str("v") != Some("1")
            || info.get_property_val_str("hint") == Some(id)
        {
            continue;
        }
        for ip in info.get_addresses() {
            let address = SocketAddr::new(ip.to_ip_addr().to_canonical(), info.port);
            let hint = Hint {
                address,
                source: Source::Mdns,
                ttl: Duration::from_secs(120),
            };
            let _ = events.try_send(Event::Hint(hint));
        }
    }
    Ok(())
}
