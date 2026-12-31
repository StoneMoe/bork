use super::*;
use std::time::{Duration, Instant};

fn wait(watch: &Subscription, check: impl Fn(&Snapshot) -> bool) {
    let end = Instant::now() + Duration::from_secs(6);
    loop {
        let snapshot = watch.snapshot();
        if check(&snapshot) {
            return;
        }
        let remain = end.saturating_duration_since(Instant::now());
        assert!(
            !remain.is_zero() && watch.wait(remain).is_some(),
            "超时 {snapshot:?}"
        );
    }
}

fn talking_peer() -> Engine {
    let engine = Engine::start(NetworkConfig::loopback(), audio::Mode::Generated).unwrap();
    engine
        .execute(Command::SetAudio(AudioSettings {
            echo: false,
            noise: false,
            ..Default::default()
        }))
        .unwrap();
    engine
}

#[test]
fn preferences_and_history_survive_restart_without_exposing_links() {
    let dir = tempfile::tempdir().unwrap();
    let open = || {
        Engine::launch(
            NetworkConfig::loopback(),
            audio::Mode::Off,
            profile::Store::open(dir.path()).unwrap(),
        )
        .unwrap()
    };
    let a = open();
    a.execute(Command::SetNickname("小城".into())).unwrap();
    a.execute(Command::SystemLanguage("zh_Hans_CN".into()))
        .unwrap();
    assert_eq!(a.snapshot().locale, Locale::Chinese);
    a.execute(Command::SystemLanguage("en-GB".into())).unwrap();
    assert_eq!(a.snapshot().locale, Locale::English);
    a.execute(Command::SetPreferences(Preferences {
        language: Language::Chinese,
        theme: Theme::Dark,
        ..Default::default()
    }))
    .unwrap();
    a.execute(Command::SystemLanguage("fr-FR".into())).unwrap();
    assert_eq!(a.snapshot().locale, Locale::Chinese);
    a.execute(Command::SetPreferences(Preferences {
        language: Language::System,
        ..a.snapshot().preferences.clone()
    }))
    .unwrap();
    assert_eq!(a.snapshot().locale, Locale::English);
    for i in 0..7 {
        a.execute(Command::Create(format!("房间 {i}"))).unwrap();
        a.execute(Command::Leave).unwrap();
    }
    let id = a.snapshot().recent[2].id;
    a.execute(Command::Rejoin(id)).unwrap();
    let first = a.snapshot().room.as_ref().unwrap().id;
    let message = || Command::SendChat {
        room: first,
        peer: None,
        text: "private-chat".into(),
        image: None,
    };
    a.execute(message()).unwrap();
    let link = a.share_invite().unwrap();
    let snapshot = a.snapshot();
    assert_eq!(snapshot.room.as_ref().unwrap().chat.len(), 1);
    assert_eq!(snapshot.recent[0].id, id);
    assert_eq!(snapshot.recent.len(), 6);
    assert!(!format!("{snapshot:?}").contains(&link));
    assert!(!a.diagnostics().unwrap().contains(&link));
    assert!(!format!("{snapshot:?}").contains("private-chat"));
    assert!(!a.diagnostics().unwrap().contains("private-chat"));
    drop(a);
    let b = open();
    assert_eq!(b.snapshot().local.nickname(), "小城");
    assert_eq!(b.snapshot().preferences.theme, Theme::Dark);
    assert_eq!(b.snapshot().recent, snapshot.recent);
    b.execute(Command::Rejoin(id)).unwrap();
    assert_ne!(b.snapshot().room.as_ref().unwrap().id, first);
    assert!(matches!(b.execute(message()), Err(Error::NotJoined)));
    assert!(b.snapshot().room.as_ref().unwrap().chat.is_empty());
    assert_eq!(b.share_invite().unwrap(), link);
    b.execute(Command::Leave).unwrap();
    assert!(matches!(b.share_invite(), Err(Error::NotJoined)));
    b.execute(Command::ForgetRoom(id)).unwrap();
    drop(b);
    assert_eq!(open().snapshot().recent.len(), 5);
    assert!(!dir.path().join("logs").exists());
}

#[test]
fn offline_report_keeps_bork_events_and_excludes_external_logs() {
    init_logging();
    let engine = Engine::new(NetworkConfig::loopback()).unwrap();
    assert!(
        engine
            .execute(Command::Join("private-link".into()))
            .is_err()
    );
    engine
        .execute(Command::SetNickname("private-name".into()))
        .unwrap();
    engine
        .execute(Command::Create("private-room".into()))
        .unwrap();
    engine
        .execute(Command::SetAudio(AudioSettings {
            input: "private-device".into(),
            ..Default::default()
        }))
        .unwrap();
    engine.execute(Command::SetCaptureMuted(true)).unwrap();
    tracing::warn!(target: "http_client", "private-query");
    tracing::debug!("diagnostic-debug-event");
    engine.execute(Command::Leave).unwrap();
    let report = engine.diagnostics().unwrap();
    assert!(report.contains("Offline"));
    assert!(report.contains("diagnostic-debug-event"));
    assert!(report.contains("InvalidInvite"));
    assert!(report.contains("手动切换静音"));
    assert!(report.contains("离开房间"));
    assert!(!report.contains("private-"));
}

#[test]
fn tracker_hides_credentials_and_unregisters_on_exit() {
    use std::io::{BufRead, BufReader, Write};
    init_logging();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let server = listener.local_addr().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut lines = BufReader::new(&socket).lines();
            let request = lines.next().unwrap().unwrap();
            for line in lines {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            let body = "d8:intervali30e5:peers0:e";
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            tx.send(request).unwrap();
        }
    });
    let engine = Engine::new(NetworkConfig {
        udp_listen: "0.0.0.0:0".parse().unwrap(),
        tracker_urls: vec![format!("http://{server}/private-path?access=private-query")],
        ..NetworkConfig::loopback()
    })
    .unwrap();
    let watch = engine.subscribe(|| {});
    engine.execute(Command::Create("测试房间".into())).unwrap();
    wait(&watch, |s| s.room.as_ref().unwrap().stage == Stage::Tracker);
    let first = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(first.contains("event=started") && first.contains("access=private-query"));
    let report = engine.diagnostics().unwrap();
    assert!(report.contains(&server.to_string()));
    assert!(report.contains("Tracker 公告结果"));
    for private in [
        "private-path",
        "private-query",
        "info_hash",
        "peer_id",
        &engine.share_invite().unwrap(),
    ] {
        assert!(!report.contains(private));
    }
    drop(engine);
    assert!(
        rx.recv_timeout(Duration::from_secs(2))
            .unwrap()
            .contains("event=stopped")
    );
}

#[test]
#[ignore = "需要可用的本机局域网接口和 mDNS 多播"]
fn mdns_only_authenticates_on_lan() {
    let local = if_addrs::get_if_addrs()
        .unwrap()
        .into_iter()
        .find(|iface| matches!(iface.ip(),std::net::IpAddr::V4(ip) if ip.is_private()))
        .unwrap()
        .ip();
    let config = NetworkConfig {
        udp_listen: std::net::SocketAddr::new(local, 0),
        ..NetworkConfig::loopback()
    };
    let a = Engine::new(config.clone()).unwrap();
    let b = Engine::new(config).unwrap();
    let first = a.subscribe(|| {});
    let second = b.subscribe(|| {});
    a.execute(Command::Create("局域网".into())).unwrap();
    let start = Instant::now();
    b.execute(Command::Join(a.share_invite().unwrap())).unwrap();
    let mut discovered = false;
    for (engine, watch) in [(&a, &first), (&b, &second)] {
        wait(watch, |s| {
            s.room.as_ref().unwrap().stage == Stage::Connected
        });
        let report = engine.diagnostic_snapshot().unwrap();
        discovered |= report
            .remote
            .values()
            .any(|h| h.source == crate::DiscoverySource::Mdns);
        assert!(
            !report
                .remote
                .values()
                .any(|h| h.source == crate::DiscoverySource::Local)
        );
        assert!(!report.mapping_enabled && !report.tracker_enabled && !report.stun_enabled);
        assert!(report.trackers.is_empty() && report.stun.is_empty());
    }
    // 任一方先解析 mDNS 即可发起认证。另一方可能先收到探测包。
    assert!(discovered);
    eprintln!("仅 mDNS 发现和双向认证 {:?}", start.elapsed());
}

fn await_file(watch: &Subscription, status: FileStatus) -> TransferId {
    wait(watch, |s| {
        s.room
            .as_ref()
            .and_then(|r| r.transfers.last())
            .is_some_and(|t| t.status == status)
    });
    watch
        .snapshot()
        .room
        .as_ref()
        .unwrap()
        .transfers
        .last()
        .unwrap()
        .id
}

#[test]
fn offers_survive_detached_ui_and_progress_during_voice() {
    init_logging();
    let a = talking_peer();
    let b = talking_peer();
    let first = a.subscribe(|| {});
    let second = b.subscribe(|| {});
    a.execute(Command::Create("文件".into())).unwrap();
    b.execute(Command::Join(a.share_invite().unwrap())).unwrap();
    // 入房提示音也会抬高播放电平。等会话可用且收到对端语音后再发送。
    wait(&first, |s| {
        !s.audio.speakers.is_empty()
            && s.room
                .as_ref()
                .is_some_and(|room| room.members.iter().any(|m| m.rtt.is_some()))
    });
    let peer = second.snapshot().room.as_ref().unwrap().id;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("报告.txt");
    let room = first.snapshot().room.as_ref().unwrap().id;
    let send = || a.share_file(room, Some(peer), path.clone()).unwrap();
    std::fs::write(&path, b"").unwrap();
    drop(second);
    let offered = send();
    assert_eq!(await_file(&first, FileStatus::Offered), offered);
    let second = b.subscribe(|| {});
    assert_eq!(await_file(&second, FileStatus::Offered), offered);
    b.execute(Command::RejectFile(offered)).unwrap();
    await_file(&first, FileStatus::Rejected);
    send();
    let id = await_file(&second, FileStatus::Offered);
    a.execute(Command::CancelFile(id)).unwrap();
    await_file(&second, FileStatus::Canceled);
    for n in [0, 6 * bork_core::room::BLOCK + 7] {
        // 每块的内容不同，后续块提前收齐时也要按文件顺序保存。
        let contents = (0..n).map(|i| (i % 251) as u8).collect::<Vec<_>>();
        std::fs::write(&path, &contents).unwrap();
        let target = dir.path().join(format!("接收-{n}"));
        send();
        let id = await_file(&second, FileStatus::Offered);
        assert!(!target.exists());
        if n > 0 {
            std::fs::write(&target, b"old").unwrap();
        }
        b.execute(Command::AcceptFile {
            room: peer,
            id,
            path: target.clone(),
            mode: SaveMode::from_dialog(&target).unwrap(),
        })
        .unwrap();
        let refreshed = b.subscribe(|| {});
        assert_eq!(await_file(&refreshed, FileStatus::Completed), id);
        assert_eq!(await_file(&first, FileStatus::Completed), id);
        assert_eq!(std::fs::read(target).unwrap(), contents);
        assert_eq!(refreshed.snapshot().room.as_ref().unwrap().id, peer);
        wait(&refreshed, |s| s.audio.playback_level > 0);
    }
    std::fs::write(&path, b"abc").unwrap();
    send();
    let id = await_file(&second, FileStatus::Offered);
    std::fs::write(&path, b"xyz").unwrap();
    let target = dir.path().join("不应覆盖");
    std::fs::write(&target, b"old").unwrap();
    b.execute(Command::AcceptFile {
        room: peer,
        id,
        path: target.clone(),
        mode: SaveMode::from_dialog(&target).unwrap(),
    })
    .unwrap();
    await_file(&second, FileStatus::Failed(FileError::Integrity));
    await_file(&first, FileStatus::Failed(FileError::Integrity));
    assert_eq!(std::fs::read(target).unwrap(), b"old");
    let report = b.diagnostics().unwrap();
    assert!(report.contains("Failed(Integrity)"));
    assert!(!report.contains("报告.txt"));
    assert!(!report.contains("不应覆盖"));
}

#[test]
fn two_way_opus_survives_detached_ui_and_independent_mutes() {
    let a = talking_peer();
    let b = talking_peer();
    let first = a.subscribe(|| {});
    let second = b.subscribe(|| {});
    a.execute(Command::Create("通话".into())).unwrap();
    let start = Instant::now();
    b.execute(Command::Join(a.share_invite().unwrap())).unwrap();
    let playing = |s: &Snapshot| s.audio.playback_level > 0 && !s.audio.speakers.is_empty();
    wait(&first, playing);
    wait(&second, playing);
    eprintln!("发现、握手和双向首帧共用时 {:?}", start.elapsed());
    let id = first.snapshot().room.as_ref().unwrap().id;
    drop(first);
    a.execute(Command::SetCaptureMuted(true)).unwrap();
    wait(&second, |s| {
        s.audio.playback_level == 0
            && s.audio.speakers.is_empty()
            && s.room
                .as_ref()
                .unwrap()
                .members
                .iter()
                .any(|p| p.id == id && p.state.muted)
    });
    let attached = a.subscribe(|| {});
    wait(&attached, |s| {
        playing(s) && !s.audio.speaking && s.local.muted
    });
    assert_eq!(attached.snapshot().room.as_ref().unwrap().id, id);
    a.execute(Command::SetPlaybackMuted(true)).unwrap();
    a.execute(Command::SetCaptureMuted(false)).unwrap();
    wait(&attached, |s| {
        s.audio.speaking && s.audio.playback_level == 0 && !s.audio.speakers.is_empty()
    });
    wait(&second, playing);
    b.execute(Command::Leave).unwrap();
    wait(&attached, |s| {
        s.room.as_ref().unwrap().members.is_empty() && s.audio.speakers.is_empty()
    });
    a.execute(Command::Leave).unwrap();
}
