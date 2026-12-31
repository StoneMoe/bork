//! 使用虚拟时钟推进真实协议，不依赖 sleep 或系统网络。
use bork_core::{Invite, protocol::PeerId, room::*};
use bytes::Bytes;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

fn endpoint(id: usize) -> SocketAddr {
    ([127, 0, 0, 1], 3000 + id as u16).into()
}

fn identity(id: usize) -> PeerId {
    PeerId::from_bytes([id as u8 + 1; 16]).unwrap()
}

#[test]
fn tracker_keeps_port_budgets_distinct_behind_one_address() {
    let start = Instant::now();
    let mut room = new_room(0, 7, start);
    let hint = |port| Hint {
        address: ([203, 0, 113, 25], port).into(),
        source: Source::Tracker,
        ttl: Duration::from_secs(60),
    };
    let mut out = vec![];
    room.handle(start, Input::Addresses(vec![hint(3001).address]), &mut out);
    room.handle(start, Input::Hint(hint(3000)), &mut out);
    assert!(
        matches!(&out[0],Action::Send {to, delivery:Delivery::Control,..} if *to==hint(3000).address)
    );
    assert!(
        !out.iter()
            .any(|a| matches!(a,Action::Send {to,..} if *to==hint(3001).address))
    );
    for second in 0..=42 {
        let now = start + Duration::from_secs(second);
        let rounds = room.prediction_rounds();
        out.clear();
        for p in [3000, 3002] {
            room.handle(now, Input::Hint(hint(p)), &mut out);
        }
        room.handle(now, Input::Tick, &mut out);
        assert!(room.prediction_rounds() - rounds <= 1);
    }
    assert_eq!(room.hints()[&hint(3000).address].rounds, 3);
    assert_eq!(room.hints()[&hint(3002).address].rounds, 3);
    room.handle(
        start + Duration::from_secs(43),
        Input::Addresses(vec![hint(3000).address]),
        &mut out,
    );
    assert!(!room.hints().contains_key(&hint(3000).address));
    assert_eq!(room.hints()[&hint(3002).address].rounds, 3);
}

#[test]
fn a_large_tracker_reply_reaches_the_last_ipv6_before_retries_overtake_it() {
    let start = Instant::now();
    let mut room = new_room(0, 7, start);
    let mut addresses: Vec<SocketAddr> = (3000..3499)
        .map(|port| ([203, 0, 113, 15], port).into())
        .collect();
    addresses.push("[2001:db8::1]:3500".parse().unwrap());
    let mut out = vec![];
    let mut seen = BTreeSet::new();
    room.handle(start, Input::Tracker(addresses.clone()), &mut out);
    while seen.len() < addresses.len() {
        let now = room.next_deadline();
        assert!(now - start < Duration::from_secs(2));
        room.handle(now, Input::Tick, &mut out);
        assert!(out.len() <= 16);
        for action in out.drain(..) {
            if let Action::Send {
                to,
                delivery: Delivery::Control,
                ..
            } = action
            {
                assert!(seen.insert(to), "首次遍历尚未结束就重复探测了 {to}");
                if seen.len() == addresses.len() {
                    break;
                }
            }
        }
    }
    assert!(seen.contains(addresses.last().unwrap()));
}

// 每个目标 IP 和端口独占一个外部端口，只放行该目标发回的 UDP。
// 测试在内存中交付真正的 BRK3 报文，不访问外部网络。
struct Nat {
    last: SocketAddr,
    stride: u16,
    bindings: BTreeMap<SocketAddr, SocketAddr>,
}

impl Nat {
    fn outgoing(&mut self, target: SocketAddr) -> SocketAddr {
        *self.bindings.entry(target).or_insert_with(|| {
            self.last.set_port(self.last.port() + self.stride);
            self.last
        })
    }

    fn observed(&self) -> Vec<SocketAddr> {
        vec![
            SocketAddr::new(self.last.ip(), self.last.port() - self.stride),
            self.last,
        ]
    }
}

#[test]
fn strict_sequential_nats_can_authenticate_with_staggered_announces() {
    let start = Instant::now();
    let mut rooms = [new_room(0, 3, start), new_room(1, 4, start)];
    let mut nats = [1, 2].map(|stride| Nat {
        last: ([203, 0, 113, stride as u8], 41000 + stride * 1000).into(),
        stride,
        bindings: BTreeMap::new(),
    });
    // 一端只收到一个 STUN 结果，另一端有两个。两侧的原地址探测数不同。
    let mappings = [vec![nats[0].last], nats[1].observed()];
    let mut out = vec![];
    for i in 0..2 {
        rooms[i].handle(start, Input::Addresses(mappings[i].clone()), &mut out);
    }
    let mut wire = VecDeque::new();
    for tick in 0..240 {
        let now = start + Duration::from_millis(50 * tick);
        for i in 0..2 {
            if tick == [0, 145][i] {
                rooms[i].handle(now, Input::Tracker(mappings[1 - i].clone()), &mut out);
            }
            rooms[i].handle(now, Input::Tick, &mut out);
            wire.extend(out.drain(..).map(|action| (i, action)));
        }
        while let Some((i, action)) = wire.pop_front() {
            let Action::Send { to, packet, .. } = action else {
                continue;
            };
            let from = nats[i].outgoing(to);
            if nats[1 - i].bindings.get(&from) != Some(&to) {
                continue;
            }
            rooms[1 - i].handle(
                now,
                Input::Packet {
                    from,
                    data: &packet,
                },
                &mut out,
            );
            wire.extend(out.drain(..).map(|action| (1 - i, action)));
        }
        if rooms.iter().all(|r| r.members().any(|m| m.rtt.is_some())) {
            break;
        }
    }
    for i in 0..2 {
        let member = rooms[i].members().next().expect("双侧映射应完成会话认证");
        let Path::Direct(actual) = member.path else {
            panic!("应当直连")
        };
        assert!(member.rtt.is_some());
        assert!(!mappings[1 - i].contains(&actual));
    }
}

fn file_offers(ids: &[TransferId]) -> Network {
    let mut net = Network::with_files(2);
    net.hint(0, 1);
    net.tick(100);
    for &id in ids {
        net.file(
            0,
            FileCommand::Offer {
                id,
                peer: Some(identity(1)),
                sent_at: 1,
                name: "报告.txt".into(),
            },
        );
        net.tick(50);
    }
    net
}

fn file_statuses(room: &Room) -> Vec<FileStatus> {
    room.transfers().map(|t| t.status).collect()
}

#[test]
fn file_window_waits_for_the_missing_block_and_the_writer() {
    let id = TransferId([1; 16]);
    let mut net = file_offers(&[id]);
    net.simulated_files = false;
    net.rooms[0].set_bulk_budget(32_000_000, 0, Duration::from_millis(16), false);
    net.file(1, FileCommand::Accept(id));
    let read = |a: &Action| matches!(a, Action::FileIo(_, FileIo::Read { len: BLOCK, .. }));
    assert!(net.flush().iter().any(|(_, a)| read(a)));
    let blocks = (PIECE / BLOCK) as u8;
    for n in 1..=blocks {
        let data = Bytes::from(vec![n; BLOCK]);
        let events = net.feed(0, Input::File(id, Ok(FileResult::Read(data))));
        assert_eq!(events.iter().any(read), n < blocks);
    }
    // 后续块先收齐。分片确认不能推进文件进度，也不能放行窗口以外的块。
    let first = net
        .queue
        .iter()
        .position(|(_, _, b)| b.len() > 1000)
        .unwrap();
    net.queue.remove(first).unwrap();
    net.tick(15);
    assert_eq!(net.rooms[0].transfers().next().unwrap().transferred, 0);
    // 原来的包序号已超出会话重放窗口。让发送方用新的包序号重传第一片。
    net.now += Duration::from_millis(500);
    net.feed(0, Input::Tick);
    let mut events: Vec<_> = net
        .flush()
        .into_iter()
        .filter(|(to, _)| *to == 1)
        .map(|(_, event)| event)
        .collect();
    for n in 1..=blocks {
        let mut writes = events.iter().filter_map(|a| match a {
            Action::FileIo(_, FileIo::Write(data)) => Some(data),
            _ => None,
        });
        assert!(writes.next().unwrap().iter().all(|&byte| byte == n));
        assert!(writes.next().is_none());
        events = net.feed(1, Input::File(id, Ok(FileResult::Written)));
    }
    assert!(net.flush().iter().any(|(_, a)| read(a)));
}

#[test]
fn canceling_a_pending_or_queued_file_preserves_the_active_transfer() {
    use FileStatus::*;
    let ids = [1, 2, 3, 4].map(|n| TransferId([n; 16]));
    let [pending, active, queued, next] = ids;
    let mut net = file_offers(&ids);
    for room in &net.rooms {
        assert_eq!(file_statuses(room), [Offered; 4]);
    }
    for id in [active, queued, next] {
        net.file(1, FileCommand::Accept(id));
    }
    net.tick(1);
    assert_eq!(
        file_statuses(&net.rooms[0]),
        [Offered, Transferring, Queued, Queued]
    );
    net.file(0, FileCommand::Cancel(pending));
    net.file(1, FileCommand::Cancel(queued));
    net.tick(5000);
    for room in &net.rooms {
        assert_eq!(
            file_statuses(room),
            [Canceled, Completed, Canceled, Completed]
        );
    }
}

#[test]
fn failed_save_and_canceled_receive_advance_the_queue_in_acceptance_order() {
    use FileStatus::*;
    let ids = [1, 2, 3].map(|n| TransferId([n; 16]));
    let [failed, last, first] = ids;
    let mut net = file_offers(&ids);
    // 让第一个文件停在创建临时文件的步骤，后两个按与提议相反的顺序确认。
    net.rooms[1]
        .file_command(net.now, FileCommand::Accept(failed), &mut vec![])
        .unwrap();
    net.file(1, FileCommand::Accept(first));
    net.tick(1);
    net.file(1, FileCommand::Accept(last));
    net.feed(1, Input::File(failed, Err(FileError::Io)));
    net.tick(1);
    assert_eq!(
        file_statuses(&net.rooms[0]),
        [Canceled, Queued, Transferring]
    );
    net.file(1, FileCommand::Cancel(first));
    net.tick(5000);
    for room in &net.rooms {
        assert_eq!(file_statuses(room)[1..], [Completed, Canceled]);
    }
}

#[test]
fn file_result_after_leave_has_no_effect() {
    let mut net = Network::new(2);
    net.hint(0, 1);
    net.tick(100);
    let id = TransferId([1; 16]);
    let offer = FileCommand::Offer {
        id,
        peer: Some(identity(1)),
        sent_at: 1,
        name: "本地".into(),
    };
    let mut actions = vec![];
    net.rooms[0]
        .file_command(net.now, offer, &mut actions)
        .unwrap();
    assert!(matches!(
        actions.last(),
        Some(Action::FileIo(_, FileIo::Hash { share: false }))
    ));
    net.feed(0, Input::Leave);
    net.flush();
    let stale = FileResult::Hashed {
        size: 4,
        digest: [0; 32],
        root: [0; 32],
    };
    let events = net.feed(0, Input::File(id, Ok(stale)));
    assert!(events.is_empty() && net.queue.is_empty());
    assert_eq!(net.rooms[0].transfers().count(), 0);
}

fn sound(kind: AudioKind, now: Instant) -> Input<'static> {
    Input::Audio {
        kind,
        timestamp: 480,
        data: Bytes::from_static(b"opus"),
        deadline: now + Duration::from_millis(20),
    }
}

fn share() -> Input<'static> {
    Input::Screen(Some(VideoFormat {
        profile: Profile::Main,
        width: 1920,
        height: 1080,
    }))
}

fn frame(key: bool) -> Input<'static> {
    Input::Video(VideoChunk {
        meta: VideoMeta {
            key,
            timestamp: 100,
            duration: 33_333,
            width: 1920,
            height: 1080,
        },
        data: Bytes::from(vec![42; 2521]),
    })
}

#[test]
fn voice_follows_bridge_once_and_survives_replay_and_forgery() {
    let mut net = Network::new(3);
    net.hint(0, 1);
    net.hint(2, 1);
    net.tick(3500);
    net.feed(0, sound(AudioKind::Microphone, net.now));
    let (from, to, packet) = net.queue.pop_front().unwrap();
    assert_eq!((from, to), (0, 1));
    let mut bad = packet.to_vec();
    bad[28] = 255;
    // 已经受托转发时，直连邻居提前送到的副本不能挡住源直发包。
    for (addr, bytes) in [
        (endpoint(0), &bad[..]),
        (endpoint(8), &packet[..]),
        (endpoint(2), &packet[..]),
    ] {
        assert!(
            net.feed(
                1,
                Input::Packet {
                    from: addr,
                    data: bytes
                }
            )
            .is_empty()
        );
    }
    let read = Input::Packet {
        from: endpoint(0),
        data: &packet,
    };
    assert!(matches!(&net.feed(1, read)[..], [Action::Audio(p)] if p.source == identity(0)));
    assert_eq!(net.queue.front().unwrap(), &(1, 2, packet.clone()));
    net.queue.push_back((from, to, packet));
    assert!(
        matches!(&net.flush()[..], [(2, Action::Audio(p))] if p.data == b"opus"[..] && p.source == identity(0))
    );
    net.feed(1, Input::Leave);
    let events = net.flush();
    assert!(
        events
            .iter()
            .any(|(owner, e)| *owner == 0 && matches!(e,Action::Forget(id) if *id == identity(2)))
    );
    net.hint(0, 2);
    net.tick(1500);
    net.feed(0, sound(AudioKind::Microphone, net.now));
    assert!(matches!(&net.flush()[..], [(2, Action::Audio(_))]));
}

#[test]
fn upload_feedback_backs_off_before_a_late_reply_and_ignores_stale_samples() {
    let mut net = Network::new(2);
    net.hint(0, 1);
    net.tick(100);
    let first = net.rooms[0]
        .upload_probe(net.now, endpoint(1), false)
        .unwrap();
    assert_eq!(first.delay, Duration::ZERO);
    let late = first.packet.unwrap();
    net.tick(30);
    let delayed = net.rooms[0]
        .upload_probe(net.now, endpoint(1), false)
        .unwrap();
    assert!(delayed.packet.is_none());
    assert!(delayed.delay >= Duration::from_millis(20));
    net.tick(120);
    let retry = net.rooms[0]
        .upload_probe(net.now, endpoint(1), false)
        .unwrap();
    let before = net.member(0, 1).rtt;
    net.queue.push_back((0, 1, late));
    net.flush();
    assert_eq!(net.member(0, 1).rtt, before);
    net.tick(6);
    net.queue.push_back((0, 1, retry.packet.unwrap()));
    net.flush();
    assert_eq!(net.member(0, 1).rtt, Some(Duration::from_millis(6)));

    // 两次探测都丢失时不能把整段等待计入已测得的去程延迟。
    for _ in 0..3 {
        let probe = net.rooms[0]
            .upload_probe(net.now, endpoint(1), true)
            .unwrap();
        assert!(probe.packet.is_some());
        assert!(probe.delay < Duration::from_millis(40));
        net.tick(150);
    }
}

#[test]
fn lost_member_state_waits_for_retransmit_then_ack_releases_latest() {
    let mut net = Network::new(2);
    net.hint(0, 1);
    net.tick(20);
    let update = |name| Input::Member(MemberState::new(name, false, false).unwrap());
    net.feed(0, update("先发"));
    assert_eq!(net.queue.len(), 1);
    net.queue.clear();
    net.feed(0, update("最新"));
    // 虚拟网络的 RTT 为零，重传超时取下限。中间无需每 10 ms 唤醒。
    assert_eq!(
        net.rooms[0].next_deadline() - net.now,
        Duration::from_millis(100)
    );
    net.tick(100);
    assert_eq!(net.member(1, 0).state.nickname(), "先发");
    net.tick(1);
    assert_eq!(net.member(1, 0).state.nickname(), "最新");
}

#[test]
fn screen_ack_requests_a_fresh_keyframe() {
    let mut net = Network::new(2);
    net.hint(0, 1);
    net.tick(100);
    net.feed(0, share());
    net.feed(0, frame(true));
    let events = net.flush();
    assert!(
        !events
            .iter()
            .any(|(_, e)| matches!(e, Action::Video { .. }))
    );
    net.feed(1, Input::Watch(Some(identity(0))));
    assert!(
        net.flush()
            .iter()
            .any(|(id, e)| *id == 0 && matches!(e, Action::RequestKeyFrame))
    );
    net.feed(0, frame(true));
    net.queue.pop_back(); // 模拟出口舍弃纠错包。
    let last = net.queue.pop_back().unwrap();
    // 后续预测帧先收齐。最后一片关键帧到达时，应立即按顺序交付。
    for _ in 0..3 {
        net.feed(0, frame(false));
    }
    net.queue.push_back(last);
    assert!(matches!(
        net.flush().as_slice(),
        [
            (1, Action::Video { unit: 2, .. }),
            (1, Action::Video { unit: 3, .. }),
            (1, Action::Video { unit: 4, .. }),
            (1, Action::Video { unit: 5, .. })
        ]
    ));
}

#[test]
fn video_parity_repairs_separate_groups_across_a_bridge() {
    let mut net = Network::new(3);
    net.hint(0, 1);
    net.hint(2, 1);
    net.tick(3500);
    net.feed(0, share());
    net.tick(100);
    net.feed(2, Input::Watch(Some(identity(0))));
    net.tick(100);
    assert!(matches!(net.member(0, 2).path, Path::Bridge { .. }));
    let Input::Video(mut key) = frame(true) else {
        unreachable!()
    };
    key.data = Bytes::from((0..14_003).map(|i| (i % 251) as u8).collect::<Vec<_>>());
    // 13 个原始分片交错分为两组。相邻两片丢失，其中一片是较短的末片。
    net.feed(0, Input::Video(key.clone()));
    net.queue.drain(11..13);
    // 另一片原始数据晚于纠错包，不能在纠错包抵达时就判定无法修复。
    let delayed = net.queue.remove(8).unwrap();
    net.queue.push_back(delayed);
    assert!(
        matches!(&net.flush()[..], [(2, Action::Video { chunk, .. })] if chunk.data == key.data)
    );

    // 同组丢两片，不能恢复，也不能把后续预测帧交给解码器。
    net.feed(0, Input::Video(key.clone()));
    net.queue.remove(2);
    net.queue.remove(0);
    net.feed(0, frame(false));
    assert!(net.flush().is_empty());
    net.feed(0, Input::Video(key));
    assert!(matches!(&net.flush()[..], [(2, Action::Video { .. })]));
}

#[test]
fn screen_uses_distinct_nonces_and_recovers_on_next_keyframe() {
    let mut net = Network::new(2);
    net.hint(0, 1);
    net.tick(1200);
    net.feed(0, share());
    net.feed(0, Input::Member(MemberState::new("", true, false).unwrap()));
    net.tick(100);
    net.feed(1, Input::Watch(Some(identity(0))));
    net.flush();
    net.feed(0, sound(AudioKind::Microphone, net.now));
    net.feed(0, sound(AudioKind::System, net.now));
    net.feed(0, frame(true));
    assert_eq!(net.queue.len(), 5);
    for (i, (_, _, raw)) in net.queue.iter().enumerate() {
        assert_eq!(
            u64::from_be_bytes(raw[21..29].try_into().unwrap()),
            i as u64 + 1
        );
    }
    // 静止窗口的小关键帧丢失第一片，纠错包先于其余分片到达。
    net.queue.swap(1, 4);
    net.queue.pop_back();
    let events = net.flush();
    assert!(
        matches!(&events[..], [(1,Action::Audio(p)), (1,Action::Video{unit:1,chunk,..})]
        if p.kind == AudioKind::System && chunk.data.len() == 2521)
    );
    net.feed(0, frame(false));
    let expired = net.queue.remove(1).unwrap();
    net.feed(0, frame(false));
    assert!(net.flush().is_empty());
    net.tick(VIDEO_MAX_AGE.as_millis() as u64);
    net.queue.push_back(expired);
    assert!(net.flush().is_empty());
    let Input::Video(mut key) = frame(true) else {
        unreachable!()
    };
    key.data.truncate(400);
    net.feed(0, Input::Video(key.clone()));
    net.queue.pop_front(); // 单片关键帧只收到纠错包。
    assert!(matches!(
        &net.flush()[..],
        [(1, Action::Video { unit: 4, chunk, .. })] if chunk.data == key.data
    ));
    // 定时清理后，迟到的两片和一个纠错包也不能恢复已过期的关键帧。
    net.feed(0, frame(true));
    let expired = net.queue.split_off(1);
    assert!(net.flush().is_empty());
    net.tick(2000);
    net.queue.extend(expired);
    assert!(net.flush().is_empty());
    let old = net.member(1, 0).screen.unwrap();
    net.feed(0, frame(true));
    let delayed = std::mem::take(&mut net.queue);
    net.feed(0, share());
    net.tick(100);
    assert_ne!(old, net.member(1, 0).screen.unwrap());
    net.queue = delayed;
    assert!(net.flush().is_empty());
}

fn new_room(id: usize, seed: u8, now: Instant) -> Room {
    let invite = Invite::new("示例房间", [11; 32]).unwrap();
    Room::new(&invite, identity(id), [seed; 32], now)
}

#[test]
fn chat_merges_peer_histories_and_ends_with_the_room() {
    let mut net = Network::new(4);
    // 同一时刻，两名成员在连通前分别发言。
    for (i, text) in [(0, "先发的消息"), (1, "另一端")] {
        net.rooms[i]
            .send_chat(net.now, 10, None, text.into(), None)
            .unwrap();
    }
    net.hint(0, 1);
    net.tick(100);
    net.hint(2, 0);
    net.hint(2, 1);
    net.tick(100);
    let history = net.rooms[2].chat().clone();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].author, identity(0));
    assert_eq!(history[1].author, identity(1));
    assert!(net.rooms[..3].iter().all(|r| r.chat() == &history));

    // 发完立刻离房，最后一条只投递给了一名成员。另一名应能补到。
    net.rooms[0]
        .send_chat(net.now, 11, None, "我先走了".into(), None)
        .unwrap();
    net.feed(0, Input::Tick);
    net.queue.retain(|&(_, to, _)| to != 2);
    net.flush();
    assert_eq!(net.rooms[2].chat().len(), 2);
    net.feed(0, Input::Leave);
    net.tick(100);
    assert_eq!(net.rooms[2].chat().len(), 3);
    let history = net.rooms[2].chat().clone();
    net.hint(3, 2);
    net.tick(100);
    assert_eq!(net.rooms[3].chat(), &history);
    for i in 1..4 {
        net.feed(i, Input::Leave);
        net.flush();
    }
    assert!(net.rooms.iter().all(|r| r.chat().is_empty()));
}

#[test]
fn keeping_room_files_available_does_not_fill_the_private_transfer_queue() {
    let mut net = Network::with_files(2);
    net.hint(0, 1);
    net.tick(100);
    // 用空文件走完请求、确认和保存，避免为名额回归测试传输 32 份正文。
    let data = std::mem::take(&mut net.files.data);
    for n in 1..=32 {
        let id = TransferId([n; 16]);
        net.file(
            0,
            FileCommand::Offer {
                id,
                peer: None,
                name: "空文件".into(),
                sent_at: 10,
            },
        );
        net.tick(100);
        net.file(1, FileCommand::Accept(id));
        net.tick(100);
    }
    assert_eq!(net.rooms[1].transfers().filter(|t| t.sharing).count(), 32);
    net.files.data = data;
    let id = TransferId([33; 16]);
    net.file(
        0,
        FileCommand::Offer {
            id,
            peer: Some(identity(1)),
            name: "私聊.txt".into(),
            sent_at: 20,
        },
    );
    net.tick(100);
    net.file(1, FileCommand::Accept(id));
    net.tick(1000);
    let private = net.rooms[1].transfers().find(|t| t.id == id).unwrap();
    assert_eq!(private.status, FileStatus::Completed);
    assert!(!private.sharing);
}

#[test]
fn only_accepted_room_files_can_be_served_by_another_member() {
    let mut net = Network::with_files(3);
    net.files.data.truncate(3 * PIECE + BLOCK + 17);
    net.hint(0, 1);
    net.tick(100);
    let public = TransferId([5; 16]);
    let private = TransferId([6; 16]);
    // 文件名、大小和摘要都相同。定向文件仍不能进入新成员的聊天或下载来源。
    for (id, peer) in [(private, Some(identity(1))), (public, None)] {
        net.file(
            0,
            FileCommand::Offer {
                id,
                peer,
                name: "地图.zip".into(),
                sent_at: 10,
            },
        );
    }
    net.tick(100);
    assert_eq!(net.rooms[0].chat()[0].peer, Some(identity(1)));
    assert_eq!(net.rooms[1].chat()[0].peer, Some(identity(0)));
    assert_eq!(net.rooms[1].chat()[1].peer, None);
    assert_eq!(net.files.manifests, 0);
    assert!(net.files.reads.is_empty());
    net.file(1, FileCommand::Accept(private));
    net.file(1, FileCommand::Accept(public));
    net.tick(1000);
    assert_eq!(net.files.manifests, 1);
    let mut received = net.rooms[1].transfers();
    assert!(!received.next().unwrap().sharing);
    assert!(received.next().unwrap().sharing);
    drop(received);
    // 下载完成前发出的取消命令不能在完成后撤下副本。
    assert!(
        net.rooms[1]
            .file_command(net.now, FileCommand::Cancel(public), &mut vec![])
            .is_err()
    );

    net.files.reads.clear();
    net.hint(2, 0);
    net.hint(2, 1);
    net.tick(100);
    let card = net.rooms[2].chat().clone();
    assert_eq!(card.len(), 1);
    assert_eq!(card[0].file, Some(public));
    assert_eq!(card[0].author, identity(0));
    let download = |net: &Network| net.rooms[2].transfers().next().unwrap().clone();
    assert_eq!(download(&net).status, FileStatus::Offered);
    assert_eq!(download(&net).transferred, 0);

    // 两个来源分担一次下载。即使是短尾片，也不能同时向两人索取。
    assert_eq!(net.files.manifests, 1);
    assert!(net.files.reads.is_empty());
    net.file(2, FileCommand::Accept(public));
    net.tick(1000);
    let saved = download(&net);
    assert_eq!(saved.status, FileStatus::Completed);
    assert_eq!(saved.transferred, saved.size);
    assert!(saved.sharing);
    assert_eq!(net.rooms[2].chat(), &card);
    assert_eq!(net.files.manifests, 2);
    let mut offsets = BTreeSet::new();
    let mut sources = BTreeSet::new();
    for &(source, offset) in &net.files.reads {
        sources.insert(source);
        assert!(offsets.insert(offset), "重复索取偏移 {offset}");
    }
    assert_eq!(sources, BTreeSet::from([0, 1]));
    assert!(offsets.into_iter().eq((0..saved.size).step_by(BLOCK)));
}

fn offer_room_file(net: &mut Network, receivers: &[usize]) -> TransferId {
    for &peer in receivers {
        net.hint(0, peer);
    }
    net.tick(100);
    let id = TransferId([7; 16]);
    net.file(
        0,
        FileCommand::Offer {
            id,
            peer: None,
            name: "共享.zip".into(),
            sent_at: 20,
        },
    );
    net.tick(100);
    id
}

#[test]
fn a_partial_room_file_block_can_arrive_slowly_but_cannot_wait_forever() {
    let mut net = Network::with_files(2);
    let id = offer_room_file(&mut net, &[1]);
    let grant_one = |net: &mut Network| {
        net.rooms[0].set_bulk_budget(1_000, 0, Duration::from_millis(10), true);
        net.feed(0, Input::Tick);
    };
    // 只让清单和正文首个分片通过，保持双方的心跳和确认畅通。
    grant_one(&mut net);
    net.file(1, FileCommand::Accept(id));
    net.tick(100);
    grant_one(&mut net);
    net.tick(31_000);
    assert_eq!(file_statuses(&net.rooms[1]), [FileStatus::Transferring]);
    assert!(!net.files.pieces.iter().any(|&(owner, _, _)| owner == 1));
    // 有新分片及相应确认时，收发双方都应允许本块超过原来的两分钟时限。
    grant_one(&mut net);
    net.tick(91_000);
    assert_eq!(file_statuses(&net.rooms[1]), [FileStatus::Transferring]);
    grant_one(&mut net);
    net.tick(90_000);
    grant_one(&mut net);
    net.tick(30_000);
    assert_eq!(
        file_statuses(&net.rooms[1]),
        [FileStatus::Failed(FileError::Timeout)]
    );
}

#[test]
fn complementary_downloads_finish_after_the_original_source_leaves() {
    let mut net = Network::with_files(4);
    net.files.data.truncate(2 * PIECE);
    let id = offer_room_file(&mut net, &[1, 2]);
    // 两人的起始片不同。只给原发送者读取一份正文的额度，然后让它离房。
    net.files.read_limit = Some(2 * PIECE / BLOCK);
    for peer in [1, 2] {
        net.file(peer, FileCommand::Accept(id));
    }
    net.tick(600);
    net.feed(0, Input::Leave);
    net.tick(100);
    for peer in [1, 2] {
        let download = net.rooms[peer].transfers().next().unwrap();
        assert_eq!(download.transferred, PIECE as u64);
        assert_eq!(download.status, FileStatus::WaitingForSource);
    }

    // 新成员只连到一个来源时缺片，连到两人时才允许下载，始终是同一条气泡。
    net.hint(3, 1);
    net.tick(100);
    let card = net.rooms[3].chat().clone();
    assert_eq!(card.len(), 1);
    assert_eq!(card[0].file, Some(id));
    assert_eq!(
        file_statuses(&net.rooms[3]),
        [FileStatus::Failed(FileError::Disconnected)]
    );
    assert!(
        net.rooms[3]
            .file_command(net.now, FileCommand::Accept(id), &mut vec![])
            .is_err()
    );
    net.hint(3, 2);
    net.tick(100);
    assert_eq!(file_statuses(&net.rooms[3]), [FileStatus::Offered]);
    assert_eq!(net.rooms[3].chat(), &card);

    net.files.read_limit = None;
    net.files.reads.clear();
    net.hint(1, 2);
    net.tick(1000);
    for peer in [1, 2] {
        assert_eq!(file_statuses(&net.rooms[peer]), [FileStatus::Completed]);
        assert_eq!(
            net.files
                .reads
                .iter()
                .filter(|&&(src, _)| src == peer)
                .count(),
            PIECE / BLOCK
        );
    }
}

#[test]
fn cancel_and_failed_save_release_room_pieces_before_retry() {
    let mut net = Network::with_files(2);
    let id = offer_room_file(&mut net, &[1]);
    let direct = TransferId([8; 16]);
    net.file(
        0,
        FileCommand::Offer {
            id: direct,
            peer: Some(identity(1)),
            name: "私聊.txt".into(),
            sent_at: 21,
        },
    );
    net.tick(100);
    net.files.read_limit = Some(PIECE / BLOCK);
    net.file(1, FileCommand::Accept(id));
    net.tick(600);
    let has_piece = |net: &Network| net.files.pieces.iter().any(|&(owner, _, _)| owner == 1);
    assert!(has_piece(&net));

    // 取消要同时撤下已校验的片，放行等待同一来源的私聊文件。
    net.file(1, FileCommand::Accept(direct));
    net.tick(100);
    assert_eq!(
        file_statuses(&net.rooms[1]),
        [FileStatus::Transferring, FileStatus::Queued]
    );
    net.file(1, FileCommand::Cancel(id));
    net.tick(1000);
    assert!(!has_piece(&net));
    assert_eq!(
        file_statuses(&net.rooms[1]),
        [FileStatus::Offered, FileStatus::Completed]
    );

    net.files.read_limit = None;
    net.files.fail_save = true;
    net.file(1, FileCommand::Accept(id));
    net.tick(1000);
    assert!(!has_piece(&net));
    let failed = net.rooms[1].transfers().next().unwrap();
    assert_eq!(failed.status, FileStatus::Failed(FileError::Io));
    assert!(failed.can_retry());
    assert!(!failed.sharing);

    net.files.fail_save = false;
    net.file(1, FileCommand::Accept(id));
    net.tick(1000);
    assert_eq!(file_statuses(&net.rooms[1]), [FileStatus::Completed; 2]);
    assert!(has_piece(&net));
}

fn chat_photo() -> ChatImage {
    // 只需要帧头和跨分片的载荷，协议不解码像素。
    let mut data = vec![0xff, 0xd8, 0xff, 0xc0, 0, 11, 8, 0, 40, 0, 80, 1, 1, 17, 0];
    data.resize(5000, 0);
    data.extend([0xff, 0xd9]);
    ChatImage {
        width: 80,
        height: 40,
        data: data.into(),
    }
}

#[test]
fn private_chat_uses_only_the_two_participants_even_after_reconnecting() {
    let mut net = Network::new(4);
    net.hint(0, 1);
    net.hint(2, 1);
    net.tick(3500);
    assert!(matches!(net.member(0, 2).path, Path::Bridge { .. }));
    let target = Some(identity(2));
    net.rooms[0].pause_bulk();
    net.rooms[0]
        .send_chat(net.now, 10, target, "私聊".into(), Some(chat_photo()))
        .unwrap();
    net.feed(0, Input::Tick);
    net.tick(20);
    assert_eq!(&*net.rooms[2].chat()[0].text, "私聊");
    // 桥接成员没有后台额度时可舍弃正文，两端负责补齐。
    net.rooms[0].set_bulk_budget(3_000_000, 0, Duration::from_millis(16), true);
    net.feed(0, Input::Tick);
    let (_, via, data) = net.queue.pop_front().unwrap();
    assert!(data.len() > 1000);
    net.feed(
        via,
        Input::Packet {
            from: endpoint(0),
            data: &data,
        },
    );
    let (from, to, _) = net.queue.pop_back().unwrap();
    assert_eq!((from, to), (1, 2));
    net.tick(300);
    assert_eq!(net.rooms[0].chat()[0].peer, target);
    assert_eq!(net.rooms[2].chat()[0].peer, Some(identity(0)));
    assert_eq!(net.rooms[2].chat()[0].image, Some(chat_photo()));
    assert!(net.rooms[1].chat().is_empty());

    // 桥接路径在第二条消息交付前中断。同一对成员重建会话后应能补齐消息。
    net.rooms[0]
        .send_chat(net.now, 10, target, "重连后可见".into(), None)
        .unwrap();
    net.now += Duration::from_secs(9);
    for i in 0..4 {
        net.feed(i, Input::Tick);
    }
    net.queue.clear();
    assert_eq!(
        net.rooms[0].send_chat(net.now, 10, target, "已离线".into(), None),
        Err(ChatError::Disconnected)
    );
    net.hint(0, 2);
    net.tick(100);
    assert_eq!(&*net.rooms[2].chat()[1].text, "重连后可见");
    assert_eq!(net.rooms[2].chat()[1].peer, Some(identity(0)));

    net.rooms[0]
        .send_chat(net.now, 10, None, "房间".into(), None)
        .unwrap();
    net.feed(0, Input::Tick);
    net.hint(3, 0);
    net.hint(3, 2);
    net.tick(100);
    assert_eq!(net.rooms[3].chat().len(), 1);
    assert_eq!(&*net.rooms[3].chat()[0].text, "房间");
}

#[test]
fn a_photo_waits_for_bulk_bandwidth_without_delaying_live_text() {
    let mut net = Network::new(3);
    net.hint(0, 1);
    net.tick(100);
    let photo = chat_photo();
    net.rooms[0].set_bulk_budget(0, 1, Duration::ZERO, true);
    net.rooms[0]
        .send_chat(net.now, 10, None, "图注".into(), Some(photo.clone()))
        .unwrap();
    net.feed(0, Input::Tick);
    net.tick(20);
    net.rooms[0]
        .send_chat(net.now, 10, None, "下一条".into(), None)
        .unwrap();
    net.feed(0, Input::Tick);
    net.tick(20);
    let partial = net.rooms[1].chat().clone();
    assert_eq!(&*partial[0].text, "图注");
    assert!(partial[0].image.as_ref().unwrap().data.is_empty());
    assert_eq!(&*partial[1].text, "下一条");

    net.rooms[0].set_bulk_budget(3_000_000, 0, Duration::from_millis(16), true);
    net.feed(0, Input::Tick);
    net.queue.pop_front(); // 丢失一个分片，后续分片先到。
    net.tick(300);
    assert_eq!(net.rooms[1].chat()[0].image, Some(photo));
    net.feed(0, Input::Leave);
    net.flush();
    net.hint(2, 1);
    net.tick(100);
    assert_eq!(net.rooms[1].chat(), net.rooms[2].chat());
}

// 模拟同一份源文件。每个块内容不同，能识别拼错顺序或把某片写到错误位置。
#[derive(Default)]
struct TestFiles {
    data: Bytes,
    manifests: usize,
    reads: Vec<(usize, u64)>,
    read_limit: Option<usize>,
    pieces: BTreeSet<(usize, TransferId, u64)>,
    fail_save: bool,
}

impl TestFiles {
    fn piece_digest(data: &[u8]) -> [u8; 32] {
        let mut hash = Sha256::new();
        for block in data.chunks(BLOCK) {
            hash.update(Sha256::digest(block));
        }
        hash.finalize().into()
    }

    fn manifest(&self) -> Bytes {
        self.data
            .chunks(PIECE)
            .flat_map(Self::piece_digest)
            .collect()
    }

    fn read(&self, offset: u64, len: usize) -> FileResult {
        let start = offset as usize;
        FileResult::Read(self.data.slice(start..start + len))
    }

    fn hash(&mut self, owner: usize, id: TransferId, share: bool) -> FileResult {
        let mut root = [0; 32];
        if share {
            for offset in (0..self.data.len()).step_by(PIECE) {
                self.pieces.insert((owner, id, offset as u64));
            }
            root = Sha256::digest(self.manifest()).into();
        }
        FileResult::Hashed {
            size: self.data.len() as u64,
            digest: Sha256::digest(&self.data).into(),
            root,
        }
    }

    fn run(
        &mut self,
        owner: usize,
        id: TransferId,
        job: FileIo,
    ) -> Option<Result<FileResult, FileError>> {
        let result = match job {
            FileIo::Hash { share } => self.hash(owner, id, share),
            FileIo::Create { .. } => FileResult::Created,
            FileIo::Read { offset, len } => self.read(offset, len),
            FileIo::ReadManifest { .. } => {
                self.manifests += 1;
                FileResult::Manifest(self.manifest())
            }
            FileIo::ReadShared {
                source,
                offset,
                len,
            } => {
                if self.read_limit == Some(self.reads.len()) {
                    return None;
                }
                let piece = offset - offset % PIECE as u64;
                assert!(
                    self.pieces.contains(&(owner, source, piece)),
                    "读取未验证的片"
                );
                self.reads.push((owner, offset));
                self.read(offset, len)
            }
            FileIo::Write(_) => FileResult::Written,
            FileIo::WritePiece {
                offset,
                data,
                expected,
            } => {
                let start = offset as usize;
                let end = (start + PIECE).min(self.data.len());
                assert_eq!(expected, Self::piece_digest(&data));
                assert!(data == self.data[start..end]);
                assert!(self.pieces.insert((owner, id, offset)), "重复写入同一片");
                FileResult::Written
            }
            FileIo::Finalize(_) if self.fail_save => return Some(Err(FileError::Io)),
            FileIo::Finalize(expected) => {
                assert_eq!(expected, Sha256::digest(&self.data)[..]);
                FileResult::Saved
            }
            FileIo::Close => {
                self.pieces
                    .retain(|&(peer, file, _)| (peer, file) != (owner, id));
                return None;
            }
        };
        Some(Ok(result))
    }
}

struct Network {
    now: Instant,
    rooms: Vec<Room>,
    queue: VecDeque<(usize, usize, Bytes)>,
    simulated_files: bool,
    files: TestFiles,
    voice_packets: Vec<usize>,
}

impl Network {
    fn new(n: usize) -> Self {
        let now = Instant::now();
        Self {
            now,
            rooms: (0..n).map(|i| new_room(i, i as u8, now)).collect(),
            queue: VecDeque::new(),
            simulated_files: false,
            files: TestFiles::default(),
            voice_packets: vec![0; n],
        }
    }

    fn with_files(n: usize) -> Self {
        let mut net = Self::new(n);
        net.simulated_files = true;
        net.files.data = (0..1024 * 1024).map(|i| (i / BLOCK) as u8).collect();
        net
    }

    fn feed(&mut self, from: usize, input: Input<'_>) -> Vec<Action> {
        let mut actions = vec![];
        self.rooms[from].handle(self.now, input, &mut actions);
        let mut events = vec![];
        for action in actions {
            match action {
                Action::Send { to, packet, .. } => {
                    assert!(packet.len() <= 1200);
                    if packet[4] == 7 {
                        self.voice_packets[from] += 1;
                    }
                    self.queue
                        .push_back((from, usize::from(to.port() - 3000), packet));
                }
                Action::SendVideo {
                    targets, packet, ..
                } => {
                    assert!(packet.len() <= 1200);
                    for to in targets.iter() {
                        self.queue
                            .push_back((from, usize::from(to.port() - 3000), packet.clone()));
                    }
                }
                Action::FileIo(id, job) if self.simulated_files => {
                    if let Some(reply) = self.files.run(from, id, job) {
                        events.extend(self.feed(from, Input::File(id, reply)));
                    }
                }
                other => events.push(other),
            }
        }
        events
    }

    fn hint(&mut self, from: usize, to: usize) {
        self.feed(
            from,
            Input::Hint(Hint {
                address: endpoint(to),
                source: Source::Local,
                ttl: Duration::from_secs(20),
            }),
        );
    }

    fn flush(&mut self) -> Vec<(usize, Action)> {
        let mut events = vec![];
        let mut count = 0;
        while let Some((from, to, bytes)) = self.queue.pop_front() {
            count += 1;
            assert!(count < 100_000, "报文未收敛");
            let input = Input::Packet {
                from: endpoint(from),
                data: &bytes,
            };
            events.extend(self.feed(to, input).into_iter().map(|event| (to, event)));
        }
        events
    }

    fn tick(&mut self, millis: u64) {
        self.flush();
        let end = self.now + Duration::from_millis(millis);
        loop {
            let next = self.rooms.iter().map(Room::next_deadline).min().unwrap();
            if next > end {
                break;
            }
            assert!(next > self.now);
            self.now = next;
            for id in 0..self.rooms.len() {
                if self.rooms[id].next_deadline() <= next {
                    self.feed(id, Input::Tick);
                }
            }
            self.flush();
        }
        self.now = end;
    }

    fn member(&self, from: usize, to: usize) -> Member {
        self.rooms[from]
            .members()
            .find(|p| p.id == identity(to))
            .unwrap()
    }

    fn file(&mut self, owner: usize, cmd: FileCommand) {
        let mut actions = vec![];
        self.rooms[owner]
            .file_command(self.now, cmd, &mut actions)
            .unwrap();
        for action in actions {
            if let Action::FileIo(id, op) = action
                && let Some(reply) = self.files.run(owner, id, op)
            {
                self.feed(owner, Input::File(id, reply));
            }
        }
        // 排队或取消只生成控制消息时，没有读写结果驱动发送。
        self.feed(owner, Input::Tick);
    }
}

#[test]
#[ignore = "需要 release 模式，运行完整 20 人、50 人加密和扇出"]
fn group_load() {
    for n in [20, 50] {
        let mut net = Network::with_files(n);
        for a in 0..n {
            for b in a + 1..n {
                net.hint(a, b);
            }
        }
        net.tick(3000);
        for room in &net.rooms {
            assert_eq!(room.members().filter(|p| p.rtt.is_some()).count(), n - 1);
        }
        // 全员发言时各成员的总负载可能恰好相等，另测一人发言能暴露转发过度集中。
        net.feed(0, sound(AudioKind::Microphone, net.now));
        let heard = net
            .flush()
            .into_iter()
            .filter(|(_, event)| matches!(event, Action::Audio(_)))
            .count();
        assert_eq!(heard, n - 1);
        assert_eq!(net.voice_packets.iter().sum::<usize>(), n - 1);
        assert!(
            net.voice_packets
                .iter()
                .all(|&count| count <= n.isqrt() + 1)
        );
        net.voice_packets.fill(0);

        net.feed(0, share());
        net.tick(100);
        for viewer in 1..n {
            net.feed(viewer, Input::Watch(Some(identity(0))));
        }
        net.tick(100);
        let id = TransferId([4; 16]);
        net.file(
            1,
            FileCommand::Offer {
                id,
                peer: Some(identity(2)),
                sent_at: 1,
                name: "负载".into(),
            },
        );
        net.tick(100);
        net.file(2, FileCommand::Accept(id));
        let start = Instant::now();
        let mut voice = 0;
        let mut video = 0;
        for tick in 0..100 {
            for owner in 0..n {
                net.feed(
                    owner,
                    Input::Audio {
                        kind: AudioKind::Microphone,
                        timestamp: 480 * (tick + 2),
                        data: Bytes::from(vec![1; 50]),
                        deadline: net.now + Duration::from_millis(20),
                    },
                );
            }
            if tick % 3 == 0 {
                let Input::Video(mut chunk) = frame(tick == 0) else {
                    unreachable!()
                };
                chunk.data = Bytes::from(vec![42; if tick == 0 { MAX_CHUNK } else { 33_333 }]);
                net.feed(0, Input::Video(chunk));
            }
            for (_, action) in net.flush() {
                match action {
                    Action::Audio(_) => voice += 1,
                    Action::Video { .. } => video += 1,
                    _ => {}
                }
            }
            net.tick(10);
        }
        assert_eq!(voice, 100 * n * (n - 1));
        assert_eq!(video, 34 * (n - 1));
        let peak = *net.voice_packets.iter().max().unwrap();
        assert_eq!(peak, 100 * (n - 1));
        let sent = net.rooms[1].transfers().next().unwrap().transferred;
        assert!(sent > 0);
        eprintln!(
            "{n} 人 1 秒，语音 {voice}，画面 {video}，文件 {sent} B，单成员最多发送 {peak} 个语音包，单线程模拟耗时 {:?}",
            start.elapsed()
        );
        net.tick(5_000);
        assert_eq!(
            net.rooms[1].transfers().next().unwrap().status,
            FileStatus::Completed
        );
    }
}

#[test]
fn lost_hello_retries_and_stale_session_cannot_remove_new_member() {
    let mut net = Network::new(2);
    net.hint(1, 0);
    let (from, to, probe) = net.queue.pop_front().unwrap();
    net.feed(
        to,
        Input::Packet {
            from: endpoint(from),
            data: &probe,
        },
    );
    let (_, _, old_hello) = net.queue.pop_front().unwrap();
    assert_eq!(old_hello[4], 2);
    net.tick(1000);
    assert_eq!(net.rooms[1].members().count(), 0);
    net.tick(1000);
    assert!(net.member(0, 1).rtt.is_some());
    net.feed(1, Input::Leave);
    let (_, _, old_leave) = net.queue.pop_front().unwrap();

    // 对端在同一地址丢失了会话，仍持有本次入房的 PeerID。
    net.rooms[1] = new_room(1, 9, net.now);
    net.hint(1, 0);
    net.flush();
    net.feed(
        1,
        Input::Packet {
            from: endpoint(0),
            data: &old_hello,
        },
    );
    net.feed(
        0,
        Input::Packet {
            from: endpoint(1),
            data: &old_leave,
        },
    );
    net.flush();
    net.feed(
        1,
        Input::Member(MemberState::new("恢复", true, false).unwrap()),
    );
    net.tick(100);
    assert_eq!(net.member(0, 1).state.nickname(), "恢复");
    net.feed(1, Input::Leave);
    net.flush();
    assert_eq!(net.rooms[0].members().count(), 0);
}

#[test]
fn unconfirmed_paths_cannot_deliver_state() {
    let mut net = Network::new(2);
    net.hint(0, 1);
    while let Some((from, to, data)) = net.queue.pop_front() {
        if data[4] == 4 {
            net.feed(
                to,
                Input::Packet {
                    from: endpoint(9),
                    data: &data,
                },
            );
            continue;
        }
        net.feed(
            to,
            Input::Packet {
                from: endpoint(from),
                data: &data,
            },
        );
    }
    assert!(net.rooms.iter().all(|r| r.members().next().is_none()));
    net.tick(1000);
    net.feed(
        1,
        Input::Member(MemberState::new("小明", false, true).unwrap()),
    );
    net.queue.clear();
    net.feed(
        1,
        Input::Member(MemberState::new("小红", true, false).unwrap()),
    );
    net.tick(1000);
    net.tick(30);
    assert_eq!(
        net.member(0, 1).state,
        MemberState::new("小红", true, false).unwrap()
    );
}

#[test]
fn bridge_then_switch_to_direct() {
    let mut net = Network::new(3);
    net.hint(0, 1);
    net.hint(2, 1);
    net.flush();
    net.tick(50);
    net.tick(50);
    net.tick(2000);
    assert!(matches!(net.member(0, 2).path, Path::Bridge { via, .. } if via == identity(1)));
    net.feed(
        2,
        Input::Member(MemberState::new("桥接", false, false).unwrap()),
    );
    net.tick(50);
    assert_eq!(net.member(0, 2).state.nickname(), "桥接");
    net.hint(0, 2);
    net.flush();
    net.tick(1000);
    assert_eq!(net.member(0, 2).path, Path::Direct(endpoint(2)));
    assert_eq!(net.member(2, 0).path, Path::Direct(endpoint(0)));
}

#[test]
fn first_eligible_bridge_exchange_rechecks_known_direct_addresses() {
    let mut net = Network::new(3);
    let mapped = |id: usize| SocketAddr::from(([203, 0, 113, 40], endpoint(id).port()));
    for i in [0, 2] {
        net.feed(i, Input::Addresses(vec![mapped(i)]));
        net.hint(i, 1);
    }
    net.tick(1900);
    for i in [0, 2] {
        net.feed(
            i,
            Input::Hint(Hint {
                address: mapped(2 - i),
                source: Source::Topology,
                ttl: Duration::from_secs(30),
            }),
        );
    }
    // 首次直连包丢失。两秒时建立单桥，原计划要到 2.4 秒才会再次尝试直连。
    net.queue.clear();
    for _ in 0..30 {
        net.now += Duration::from_millis(10);
        for i in 0..3 {
            net.feed(i, Input::Tick);
        }
        net.flush();
    }
    for i in [0, 2] {
        assert_eq!(net.member(i, 2 - i).path, Path::Direct(endpoint(2 - i)));
    }
}

#[test]
fn codec_choice_follows_viewers_including_those_behind_a_bridge() {
    let mut net = Network::new(3);
    net.hint(0, 1);
    net.hint(2, 1);
    net.tick(3500);
    assert_eq!(net.member(0, 2).update_required(), None);

    let advanced = VideoCodecs::new(true, true);
    let watch = |codecs| Input::WatchWithCodecs(identity(0), codecs);
    net.feed(0, share());
    net.tick(100);
    net.feed(2, watch(advanced));
    net.tick(100);
    assert_eq!(net.rooms[0].viewer_codecs(), Some(advanced));

    net.feed(
        0,
        Input::Screen(Some(VideoFormat {
            profile: Profile::Av1,
            width: 1920,
            height: 1080,
        })),
    );
    net.tick(100);
    assert_eq!(net.rooms[0].viewer_codecs(), Some(advanced));
    assert_eq!(
        net.member(2, 0).screen.unwrap().format.profile,
        Profile::Av1
    );
    net.feed(2, watch(advanced));
    net.tick(100);
    net.feed(0, frame(true));
    assert!(matches!(&net.flush()[..], [(2, Action::Video { .. })]));

    // 中转者开始观看，但尚未报告可用的解码器。
    net.feed(1, Input::Watch(Some(identity(0))));
    net.tick(100);
    assert_eq!(net.rooms[0].viewer_codecs(), Some(VideoCodecs::default()));
    net.feed(0, frame(true));
    assert!(net.queue.is_empty());
    net.feed(1, watch(VideoCodecs::new(true, false)));
    net.tick(100);
    assert_eq!(
        net.rooms[0].viewer_codecs(),
        Some(VideoCodecs::new(true, false))
    );
    net.feed(1, Input::Watch(None));
    net.tick(100);
    assert_eq!(net.rooms[0].viewer_codecs(), Some(advanced));
    net.feed(0, frame(true));
    assert!(matches!(&net.flush()[..], [(2, Action::Video { .. })]));
}

#[test]
fn sharing_only_reaches_viewers_across_a_bridge_and_stops_on_unwatch() {
    let mut net = Network::new(3);
    net.hint(0, 1);
    net.hint(2, 1);
    net.tick(3500);
    net.feed(0, share());
    net.tick(100);
    net.feed(0, frame(true));
    net.feed(0, sound(AudioKind::System, net.now));
    assert!(net.queue.is_empty());
    net.feed(2, Input::Watch(Some(identity(0))));
    net.tick(100);
    net.feed(0, frame(true));
    net.feed(0, sound(AudioKind::System, net.now));
    assert!(
        matches!(&net.flush()[..], [(2, Action::Video { .. }), (2, Action::Audio(p))] if p.kind == AudioKind::System)
    );
    assert!(matches!(net.member(0, 2).path, Path::Bridge { .. }));
    net.feed(1, Input::Watch(Some(identity(0))));
    assert!(
        net.flush()
            .iter()
            .any(|(id, event)| *id == 0 && matches!(event, Action::RequestKeyFrame))
    );
    net.feed(1, Input::Watch(None));
    net.tick(100);
    net.feed(2, Input::Watch(None));
    net.tick(100);
    net.feed(0, frame(true));
    net.feed(0, sound(AudioKind::System, net.now));
    assert!(net.queue.is_empty());
    net.feed(0, sound(AudioKind::Microphone, net.now));
    assert_eq!(net.flush().len(), 2);
}

#[test]
fn congestion_keeps_the_viewer_but_stopping_cancels_resume() {
    let mut net = Network::new(2);
    net.hint(0, 1);
    net.tick(1200);
    net.feed(0, share());
    net.tick(100);
    assert_eq!(net.rooms[0].stable_screen_targets(), 0);
    net.feed(1, Input::Watch(Some(identity(0))));
    net.tick(100);
    assert_eq!(net.rooms[0].stable_screen_targets(), 1);
    let original = net.member(1, 0).screen.unwrap();
    net.feed(0, frame(true));
    assert!(matches!(&net.flush()[..], [(1, Action::Video { .. })]));

    net.feed(0, Input::PauseScreen);
    net.tick(100);
    assert!(net.member(1, 0).screen.unwrap().paused);
    assert_eq!(net.rooms[0].stable_screen_targets(), 0);
    net.feed(0, frame(true));
    net.feed(0, sound(AudioKind::System, net.now));
    assert!(net.queue.is_empty());
    net.feed(0, sound(AudioKind::Microphone, net.now));
    assert!(matches!(&net.flush()[..], [(1, Action::Audio(p))] if p.kind == AudioKind::Microphone));

    net.tick(6000);
    assert_eq!(net.member(1, 0).screen, Some(original));
    net.feed(0, frame(false));
    assert!(net.flush().is_empty());
    net.feed(0, frame(true));
    net.feed(0, sound(AudioKind::System, net.now));
    assert!(
        matches!(&net.flush()[..], [(1, Action::Video { .. }), (1, Action::Audio(p))] if p.kind == AudioKind::System)
    );

    net.feed(0, Input::PauseScreen);
    net.tick(100);
    // 暂停期间窗口放大并重建编码器，仍需等网络恢复。
    net.feed(0, share());
    net.tick(100);
    assert!(net.member(1, 0).screen.unwrap().paused);
    net.feed(0, Input::Screen(None));
    net.tick(16000);
    assert!(net.member(1, 0).screen.is_none());
}

#[test]
fn small_mesh_sends_voice_directly_and_only_selected_video() {
    let mut net = Network::new(3);
    net.hint(0, 1);
    net.hint(0, 2);
    net.hint(1, 2);
    net.tick(3500);
    net.feed(0, share());
    net.tick(100);
    net.feed(2, Input::Watch(Some(identity(0))));
    net.flush();
    net.feed(0, sound(AudioKind::Microphone, net.now));
    assert_eq!(net.queue.len(), 2);
    assert_eq!(net.flush().len(), 2);
    net.feed(0, frame(true));
    assert!(matches!(&net.flush()[..], [(2, Action::Video { .. })]));
}
