use super::{Event, Events, Hint, Source};
use socket2::{Domain, Protocol, Socket, Type};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;

const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 66, 75);
const PORT: u16 = 49736;

fn multicast() -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, PORT)).into())?;
    socket.join_multicast_v4(&GROUP, &Ipv4Addr::LOCALHOST)?;
    socket.set_multicast_if_v4(&Ipv4Addr::LOCALHOST)?;
    socket.set_multicast_ttl_v4(0)?;
    socket.set_multicast_loop_v4(true)?;
    socket.set_nonblocking(true)?;
    UdpSocket::from_std(socket.into())
}

fn announce(tag: [u8; 16], id: &str, mut addr: SocketAddr) -> Vec<u8> {
    if addr.ip().is_unspecified() {
        addr.set_ip(if addr.is_ipv4() {
            Ipv4Addr::LOCALHOST.into()
        } else {
            Ipv6Addr::LOCALHOST.into()
        });
    }
    let text = addr.to_string();
    let mut data = b"BORKLOC1".to_vec();
    data.extend_from_slice(&tag);
    data.extend_from_slice(&[id.len() as u8, text.len() as u8]);
    data.extend_from_slice(id.as_bytes());
    data.extend_from_slice(text.as_bytes());
    data
}

fn parse(packet: &[u8], tag: &[u8; 16], own: &str) -> Option<SocketAddr> {
    let (head, body) = packet.split_first_chunk::<26>()?;
    if &head[..8] != b"BORKLOC1" || &head[8..24] != tag {
        return None;
    }
    let (id, addr) = body.split_at_checked(head[24] as usize)?;
    if !(1..=64).contains(&id.len()) || id == own.as_bytes() || addr.len() != head[25] as usize {
        return None;
    }
    str::from_utf8(addr).ok()?.parse().ok()
}

pub(super) async fn same_host(
    tag: [u8; 16],
    id: &str,
    addr: SocketAddr,
    local: &[IpAddr],
    events: &Events,
) -> io::Result<()> {
    let socket = multicast()?;
    let message = announce(tag, id, addr);
    let mut timer = tokio::time::interval(Duration::from_millis(500));
    let mut buf = [0; 200];
    loop {
        tokio::select! {
            _ = timer.tick() => { socket.send_to(&message, (GROUP, PORT)).await?; }
            received = socket.recv_from(&mut buf) => {
                let (n, source) = received?;
                if !source.ip().is_loopback() { continue; }
                let Some(address) = parse(&buf[..n], &tag, id) else { continue; };
                if address.ip().is_loopback() || local.contains(&address.ip()) {
                    let hint = Hint { address, source: Source::Local, ttl: Duration::from_secs(4) };
                    let _ = events.try_send(Event::Hint(hint));
                }
            }
        }
    }
}
