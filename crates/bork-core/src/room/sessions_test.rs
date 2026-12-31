use super::*;
use protocol::{Control, Session};

fn addr(port: u16) -> SocketAddr {
    ([203, 0, 113, 1], port).into()
}

fn receive(room: &mut Room, from: SocketAddr, data: &[u8]) -> Vec<Bytes> {
    let mut out = vec![];
    room.handle(room.now, Input::Packet { from, data }, &mut out);
    out.into_iter()
        .filter_map(|action| match action {
            Action::Send { to, packet, .. } if to == from => Some(packet),
            _ => None,
        })
        .collect()
}

fn pending() -> (Room, Session, Bytes) {
    let invite = Invite::new("换路", [7; 32]).unwrap();
    let local = PeerId::from_bytes([2; 16]).unwrap();
    let remote = PeerId::from_bytes([1; 16]).unwrap();
    let mut room = Room::new(&invite, local, [1; 32], Instant::now());
    let mut rng = ChaCha20Rng::from_seed([2; 32]);
    let start = room.keys.initiate(remote, local, &mut rng).unwrap();
    let reply = receive(&mut room, addr(4000), start.hello().packet());
    let hello = room.keys.parse_hello(&reply[0]).unwrap();
    (room, start.finish(hello).unwrap(), reply[1].clone())
}

fn pong(remote: &mut Session, ping: &[u8]) -> Vec<u8> {
    let Some(Control::Ping { sequence }) = remote.open_control(ping) else {
        panic!("预期收到已认证的 Ping");
    };
    remote.pong(sequence, None).unwrap()
}

fn introduce(room: &mut Room, remote: &mut Session, from: SocketAddr, ping: &[u8], intro: Bytes) {
    let packets = receive(room, from, &pong(remote, ping));
    assert!(room.fanout.is_empty());
    assert!(room.members().next().is_none());
    let mut reliable = Reliable::default();
    let first = remote.open_data(&packets[0]).unwrap();
    let (channel, _) = reliable.receive(first, room.now, Duration::ZERO).unwrap();
    assert_eq!(channel, Channel::Member);
    reliable.queue(channel, intro);
    let (_, reply) = reliable.poll(room.now, usize::MAX).unwrap();
    let packets = receive(room, from, &remote.reliable(&reply).unwrap());
    // 声明和确认同包到达时，对端仍在等本机的确认，不能让业务消息抢先。
    let first = remote.open_data(&packets[0]).unwrap();
    reliable.receive(first, room.now, Duration::ZERO);
    assert!(reliable.introduction_acked());
}

fn connect(room: &mut Room, remote: &mut Session, from: SocketAddr, ping: &[u8]) {
    let intro = ClientInfo::announcement(&MemberState::default());
    introduce(room, remote, from, ping, intro);
}

#[test]
fn incompatible_members_only_show_who_needs_to_update() {
    let state = MemberState::new("访客", false, false).unwrap();
    let mut newer = ClientInfo::announcement(&state).to_vec();
    newer[1..3].copy_from_slice(&(PROTOCOL_VERSION + 1).to_be_bytes());
    for (intro, update) in [
        (state.encode(), UpdateRequired::Peer),
        (Bytes::from(newer), UpdateRequired::Local),
    ] {
        let (mut room, mut remote, ping) = pending();
        introduce(&mut room, &mut remote, addr(4000), &ping, intro);
        let member = room.members().next().unwrap();
        assert_eq!(member.state.nickname(), "访客");
        assert_eq!(member.update_required(), Some(update));
        assert!(member.rtt.is_none() && room.fanout.is_empty());
        assert_eq!(
            room.send_chat(room.now, 1, Some(member.id), "私聊".into(), None),
            Err(ChatError::Disconnected)
        );
        assert!(room.chat().is_empty());
    }
}

#[test]
fn delayed_confirmation_keeps_member_changes_and_allows_business_retry() {
    let (mut room, mut remote, ping) = pending();
    let peer = addr(4000);
    let first = receive(&mut room, peer, &pong(&mut remote, &ping));
    let mut tx = Reliable::default();
    let state = MemberState::new("访客", false, false).unwrap();
    tx.queue(Channel::Member, ClientInfo::announcement(&state));
    let (_, intro) = tx.poll(room.now, usize::MAX).unwrap();
    let reply = receive(&mut room, peer, &remote.reliable(&intro).unwrap());
    assert_eq!(reply.len(), 1);
    assert!(room.members().next().is_none());

    // 对端已收到自己的确认，改名可以先到。此时仍不应把成员交给业务层。
    tx.receive(
        remote.open_data(&reply[0]).unwrap(),
        room.now,
        Duration::ZERO,
    );
    let renamed = MemberState::new("改名", true, false).unwrap();
    tx.queue(Channel::Member, renamed.encode());
    let (_, update) = tx.poll(room.now, usize::MAX).unwrap();
    receive(&mut room, peer, &remote.reliable(&update).unwrap());
    assert!(room.members().next().is_none());

    // 本机的声明尚未获确认。提前抵达的分配不能占用可靠通道的接收序号。
    let target = PeerId::from_bytes([3; 16]).unwrap();
    tx.queue(Channel::Fanout, topology::encode_assignment(&[target]));
    let (_, data) = tx.poll(room.now, usize::MAX).unwrap();
    assert!(receive(&mut room, peer, &remote.reliable(&data).unwrap()).is_empty());
    let id = remote.hello().peer_id();
    assert!(room.peers[&id].forward_to.is_empty());

    tx.receive(
        remote.open_data(&first[0]).unwrap(),
        room.now,
        Duration::ZERO,
    );
    let (_, ack) = tx.poll(room.now, usize::MAX).unwrap();
    receive(&mut room, peer, &remote.reliable(&ack).unwrap());
    assert_eq!(room.members().next().unwrap().state, renamed);
    receive(&mut room, peer, &remote.reliable(&data).unwrap());
    assert_eq!(room.peers[&id].forward_to, [target]);
}

#[test]
fn a_ping_arriving_before_hello_does_not_cost_a_heartbeat() {
    let peer = addr(4000);
    for delayed in [false, true] {
        let (mut room, mut remote, first) = pending();
        let send_ping = |room: &mut Room, remote: &mut Session| {
            let (_, packet) = remote.ping().unwrap();
            receive(room, peer, &packet)
                .into_iter()
                .find(|p| protocol::packet_kind(p) == Some(PING))
        };
        let baseline = Duration::from_millis(60);
        room.now += baseline;
        let retry = send_ping(&mut room, &mut remote).unwrap();
        assert!(send_ping(&mut room, &mut remote).is_none());
        assert!(room.fanout.is_empty());
        let packet = if delayed { first } else { retry };
        room.now += Duration::from_millis(140);
        connect(&mut room, &mut remote, peer, &packet);
        assert_eq!(room.fanout.len(), 1);
        let link = room.peers[&remote.hello().peer_id()]
            .active
            .as_ref()
            .unwrap();
        assert_eq!(link.min_rtt(), Some(baseline));
        assert!(link.rtt().unwrap() > baseline);
    }
}

#[test]
fn recent_address_is_probed_soon_after_a_handshake_times_out() {
    let peer = addr(4000);
    for renew in [false, true] {
        let (mut room, _, _) = pending();
        let start = room.now;
        // 上一次已验证的地址还在等待新握手。Tracker 也可能再次报告同一端口。
        room.remember_path(peer);
        if renew {
            room.tracker_hints(vec![peer]);
        }
        let mut now = start;
        let mut out = vec![];
        while now <= start + TIMEOUT + discovery::PROBE_INTERVAL {
            room.handle(now, Input::Tick, &mut out);
            if out.iter().any(|p| {
                matches!(p, Action::Send {to, packet, ..}
                if *to == peer && protocol::packet_kind(packet) == Some(protocol::PROBE))
            }) {
                break;
            }
            out.clear();
            now += Duration::from_millis(500);
        }
        assert!((start + TIMEOUT..=start + TIMEOUT + discovery::PROBE_INTERVAL).contains(&now));
    }
}

#[test]
fn later_hellos_do_not_invalidate_a_pending_path() {
    let (mut room, mut remote, _) = pending();
    let ping = receive(&mut room, addr(4001), remote.hello().packet());
    for port in 4002..4010 {
        receive(&mut room, addr(port), remote.hello().packet());
    }
    // 两次常规心跳之后，首轮探测的回复仍能完成建连。
    let sent = room.now;
    room.handle(sent + PING_INTERVAL, Input::Tick, &mut vec![]);
    room.handle(sent + Duration::from_millis(2200), Input::Tick, &mut vec![]);
    connect(&mut room, &mut remote, addr(4001), &ping[0]);
    assert_eq!(room.members().next().unwrap().rtt, Some(room.now - sent));
    assert_eq!(
        room.members().next().unwrap().path,
        Path::Direct(addr(4001))
    );

    // 已经采用新一轮的测量后，更早的回复即使认证通过也不能覆盖 RTT。
    let old = heartbeat(&mut room, addr(4001));
    let new = heartbeat(&mut room, addr(4001));
    let latency = Duration::from_millis(30);
    room.now += latency;
    receive(&mut room, addr(4001), &pong(&mut remote, &new));
    room.now += latency;
    receive(&mut room, addr(4001), &pong(&mut remote, &old));
    assert_eq!(room.members().next().unwrap().rtt, Some(latency));
}

#[test]
fn a_lost_first_ping_does_not_hide_the_next_slow_reply() {
    let (mut room, mut remote, _) = pending();
    let peer = addr(4000);
    let second = heartbeat(&mut room, peer);
    let third = heartbeat(&mut room, peer);
    // 第一轮丢失。第二轮的回复晚于第三轮发出，仍在故障切换等待期内。
    let delay = Duration::from_millis(100);
    room.now += delay;
    connect(&mut room, &mut remote, peer, &second);
    assert_eq!(
        room.members().next().unwrap().rtt,
        Some(PING_INTERVAL + delay)
    );
    receive(&mut room, peer, &pong(&mut remote, &third));
    assert_eq!(room.members().next().unwrap().rtt, Some(delay));
}

#[test]
fn late_tick_includes_the_last_heartbeat_group() {
    let (mut room, mut remote, _) = pending();
    let peer = addr(4000);
    // 加上已有的对端，刚好超过小房间人数，触发分批心跳。
    for n in 3..3 + topology::SMALL_ROOM_PEERS as u8 {
        room.initiate(
            PeerId::from_bytes([n; 16]).unwrap(),
            Path::Direct(addr(4000 + u16::from(n))),
        );
    }
    // 对端在最后一组。计时器越过下一轮的起点，仍应发出上一轮的常规探测。
    room.handle(room.next_ping, Input::Tick, &mut vec![]);
    let late = room.next_ping + Duration::from_millis(10);
    let ping = ping_at(&mut room, peer, late);
    connect(&mut room, &mut remote, peer, &ping);
    assert_eq!(room.members().count(), 1);
}

#[test]
fn upload_probes_do_not_reconnect_or_replace_a_newer_measurement() {
    let (mut room, mut remote, first) = pending();
    let peer = addr(4000);
    connect(&mut room, &mut remote, peer, &first);

    let old = heartbeat(&mut room, peer);
    let old_reply = pong(&mut remote, &old);
    let latency = Duration::from_millis(30);
    room.now += latency;
    let ping = room
        .upload_probe(room.now, peer, true)
        .unwrap()
        .packet
        .unwrap();
    room.now += latency;
    receive(&mut room, peer, &pong(&mut remote, &ping));
    room.now += latency;
    receive(&mut room, peer, &old_reply);
    assert_eq!(room.members().next().unwrap().rtt, Some(latency));

    // 回程静默一轮后复查。复查本身不能推迟失联判定，迟到的回复也不能恢复路径。
    heartbeat(&mut room, peer);
    assert!(room.next_recheck.is_none());
    heartbeat(&mut room, peer);
    let due = room.next_ping;
    let (recheck, _) = room.next_recheck.unwrap();
    assert!(recheck < due);
    let check = ping_at(&mut room, peer, recheck);
    let delayed = pong(&mut remote, &check);
    room.handle(due, Input::Tick, &mut vec![]);
    assert!(room.next_recheck.is_none());
    assert!(room.fanout.is_empty());
    receive(&mut room, peer, &delayed);
    assert!(room.members().next().unwrap().rtt.is_none());

    let fresh = heartbeat(&mut room, peer);
    room.now += latency;
    receive(&mut room, peer, &pong(&mut remote, &fresh));
    assert_eq!(room.members().next().unwrap().rtt, Some(latency));
    assert_eq!(room.fanout.len(), 1);
}

#[test]
fn successful_heartbeat_retires_an_older_probe() {
    let (mut room, mut remote, first) = pending();
    let peer = addr(4000);
    connect(&mut room, &mut remote, peer, &first);

    room.upload_probe(room.now, peer, false).unwrap();
    let next = heartbeat(&mut room, peer);
    receive(&mut room, peer, &pong(&mut remote, &next));

    // 首次探测没有回复，但后来的常规心跳已经确认路径。新上传不应报告这次旧丢包。
    room.upload_probe(room.now, peer, false).unwrap();
    let link = room.peers.values().next().unwrap().active.as_ref().unwrap();
    assert!(!link.recent_probe_loss(room.now));
}

#[test]
fn rebinding_needs_a_fresh_ping_and_a_matching_return_path() {
    let (mut room, mut remote, first) = pending();
    let old = addr(4000);
    let new = addr(4001);
    let other = addr(4002);
    let (_, early) = remote.ping().unwrap();
    assert!(receive(&mut room, new, &early).is_empty());
    connect(&mut room, &mut remote, old, &first);
    let before = room.members().next().unwrap();
    room.now += PING_INTERVAL;
    let (_, ping) = remote.ping().unwrap();
    let mut bad = ping.clone();
    *bad.last_mut().unwrap() ^= 1;
    assert!(receive(&mut room, new, &bad).is_empty());
    let challenge = receive(&mut room, new, &ping);
    assert_eq!(challenge.len(), 1);
    assert_eq!(challenge[0].len(), ping.len());
    assert!(receive(&mut room, other, &ping).is_empty());
    let (ping_sequence, crossed) = remote.ping().unwrap();
    let reply = receive(&mut room, new, &crossed);
    assert_eq!(
        remote.open_control(&reply[0]),
        Some(Control::Pong {
            ping_sequence,
            reception: Some(protocol::Reception {
                elapsed_ms: PING_INTERVAL.as_millis() as u32,
                loss: protocol::VoiceLoss::default()
            })
        })
    );
    let response = pong(&mut remote, &challenge[0]);
    receive(&mut room, other, &response);
    assert_eq!(room.members().next().unwrap().path, Path::Direct(old));
    receive(&mut room, new, &response);
    let after = room.members().next().unwrap();
    assert_eq!(after.path, Path::Direct(new));
    assert_eq!(after.session_id, before.session_id);
}

fn heartbeat(room: &mut Room, addr: SocketAddr) -> Bytes {
    ping_at(room, addr, room.now + PING_INTERVAL)
}

fn ping_at(room: &mut Room, addr: SocketAddr, at: Instant) -> Bytes {
    let mut out = vec![];
    room.handle(at, Input::Tick, &mut out);
    out.into_iter()
        .find_map(|action| match action {
            Action::Send { to, packet, .. } if to == addr && packet[4] == PING => Some(packet),
            _ => None,
        })
        .unwrap()
}

#[test]
fn simultaneous_checks_converge_when_each_side_prefers_a_different_path() {
    let invite = Invite::new("双栈", [8; 32]).unwrap();
    let now = Instant::now();
    let new = |id| {
        Room::new(
            &invite,
            PeerId::from_bytes([id; 16]).unwrap(),
            [id; 32],
            now,
        )
    };
    let (mut a, mut b) = (new(1), new(2));
    let v4 = addr(4000);
    let v6 = "[2001:db8::1]:4000".parse().unwrap();
    let hello = receive(&mut a, v4, &b.keys.probe(b.local));
    let reply = receive(&mut b, v4, &hello[0]);
    let ping4 = receive(&mut a, v4, &reply[0]);
    let ping6 = receive(&mut a, v6, &reply[0]);
    let other6 = receive(&mut b, v6, &hello[0]);
    let pong4 = receive(&mut b, v4, &ping4[0]);
    let pong6 = receive(&mut b, v6, &ping6[0]);
    let other_pong4 = receive(&mut a, v4, &reply[1]);
    let other_pong6 = receive(&mut a, v6, &other6[0]);
    // 两条路径都可达，首次确认的顺序相反。
    receive(&mut a, v4, &pong4[0]);
    receive(&mut a, v6, &pong6[0]);
    receive(&mut b, v6, &other_pong6[0]);
    receive(&mut b, v4, &other_pong4[0]);
    let from_a = heartbeat(&mut a, v4);
    let from_b = heartbeat(&mut b, v6);
    let check4 = receive(&mut b, v4, &from_a);
    let check6 = receive(&mut a, v6, &from_b);
    let answer4 = receive(&mut a, v4, &check4[0]);
    let answer6 = receive(&mut b, v6, &check6[0]);
    receive(&mut a, v6, &answer6[0]);
    receive(&mut b, v4, &answer4[0]);
    for room in [&a, &b] {
        assert_eq!(
            room.peers
                .values()
                .next()
                .unwrap()
                .transport()
                .unwrap()
                .path(),
            Path::Direct(v4)
        );
    }
}
