use if_addrs::Interface;
use std::net::SocketAddr;

/// 诊断页每次打开时独立查询，不读取或更新房间的入房结果。
pub fn public_route_uses_tunnel() -> Option<bool> {
    #[cfg(windows)]
    return check(&[]);
    #[cfg(not(windows))]
    check(&if_addrs::get_if_addrs().ok()?)
}

pub(super) fn check(interfaces: &[Interface]) -> Option<bool> {
    // 只查询路由，不发包。固定目标能覆盖用两条 /1 接管公网的情况，但不能代表所有分流规则。
    let v4 = SocketAddr::from(([1, 1, 1, 1], 443));
    let v6 = SocketAddr::from(([0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111], 443));
    match via_tunnel(v4, interfaces) {
        Some(true) => Some(true),
        v4_result => via_tunnel(v6, interfaces).or(v4_result),
    }
}

#[cfg(windows)]
fn via_tunnel(target: SocketAddr, _: &[Interface]) -> Option<bool> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetBestRoute2, GetIfEntry2Ex, MIB_IF_ROW2, MIB_IPFORWARD_ROW2,
        MibIfEntryNormalWithoutStatistics,
    };
    let destination = socket2::SockAddr::from(target);
    let mut route = MIB_IPFORWARD_ROW2::default();
    let mut source = Default::default();
    // SAFETY: 目标地址在调用期间有效，输出指向独立的可写结构。由系统选择源地址。
    let status = unsafe {
        GetBestRoute2(
            std::ptr::null(),
            0,
            std::ptr::null(),
            destination.as_ptr().cast(),
            0,
            &mut route,
            &mut source,
        )
    };
    if status != 0 {
        return None;
    }
    let mut interface = MIB_IF_ROW2 {
        InterfaceLuid: route.InterfaceLuid,
        ..Default::default()
    };
    // SAFETY: 用所选路由的 LUID 查询接口，结构由调用方持有。
    let status = unsafe { GetIfEntry2Ex(MibIfEntryNormalWithoutStatistics, &mut interface) };
    (status == 0).then(|| is_tunnel(&interface))
}

#[cfg(windows)]
fn is_tunnel(interface: &windows_sys::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2) -> bool {
    use windows_sys::Win32::NetworkManagement::{
        IpHelper::{IF_TYPE_PROP_VIRTUAL, IF_TYPE_TUNNEL},
        Ndis::{NdisMediumIP, TUNNEL_TYPE_6TO4, TUNNEL_TYPE_ISATAP, TUNNEL_TYPE_TEREDO},
    };
    match interface.Type {
        // IPv6 过渡机制本身不表示用户启用了 VPN。
        IF_TYPE_TUNNEL => !matches!(
            interface.TunnelType,
            TUNNEL_TYPE_6TO4 | TUNNEL_TYPE_ISATAP | TUNNEL_TYPE_TEREDO
        ),
        IF_TYPE_PROP_VIRTUAL => interface.MediaType == NdisMediumIP,
        _ => false,
    }
}

#[cfg(not(windows))]
fn via_tunnel(target: SocketAddr, interfaces: &[Interface]) -> Option<bool> {
    use std::net::UdpSocket;

    // UDP connect 只让内核选择源地址。绑定指定 IP 会使查询失去意义。
    let local = if target.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = UdpSocket::bind(local).ok()?;
    socket.connect(target).ok()?;
    let source = socket.local_addr().ok()?.ip();
    let mut matches = interfaces.iter().filter(|i| i.ip() == source);
    let interface = matches.next()?;
    // 同一地址属于不同网卡时，仅凭源 IP 无法确定出口。
    if matches.any(|i| i.name != interface.name) {
        return None;
    }
    Some(is_tunnel(interface))
}

#[cfg(target_vendor = "apple")]
fn is_tunnel(interface: &Interface) -> bool {
    interface.is_p2p() && (interface.name.starts_with("utun") || interface.name.starts_with("tun"))
}

#[cfg(target_os = "android")]
fn is_tunnel(interface: &Interface) -> bool {
    // 系统 IKEv2 使用的 IPsec 接口不一定带有点对点标志。
    let name = &interface.name;
    name.strip_prefix("ipsec")
        .is_some_and(|id| id.parse::<u32>().is_ok())
        || (interface.is_p2p() && name.starts_with("tun"))
}

#[cfg(target_os = "linux")]
fn is_tunnel(interface: &Interface) -> bool {
    if !interface.is_p2p() {
        return false;
    }
    let path = std::path::Path::new("/sys/class/net").join(&interface.name);
    path.join("tun_flags").exists()
        || std::fs::read_to_string(path.join("uevent"))
            .is_ok_and(|info| info.lines().any(|line| line == "DEVTYPE=wireguard"))
}

#[cfg(not(any(
    windows,
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple"
)))]
fn is_tunnel(_: &Interface) -> bool {
    false
}
