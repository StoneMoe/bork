//! 仅采集本测试创建的色块窗口，关闭声音采集并禁用公网发现。
use super::fixture::test_source;
use super::{Decoder, gpu::TestTarget};
use bork_engine::{Command, Engine, NetworkConfig, Stage, VideoReader};
use eframe::wgpu;
use std::time::{Duration, Instant};

fn wait(engine: &Engine, f: impl Fn(&bork_engine::RoomSnapshot) -> bool) {
    let watch = engine.subscribe(|| {});
    let start = Instant::now();
    loop {
        let snapshot = watch.snapshot();
        let room = snapshot.room.as_ref().unwrap();
        assert!(
            room.share.video_error.is_none(),
            "采集错误 {:?}",
            room.share.video_error
        );
        if f(room) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "等待共享或成员超时"
        );
        watch.wait(Duration::from_millis(50));
    }
}

fn reader(sender: &Engine, receiver: &Engine) -> VideoReader {
    wait(receiver, |r| r.members.iter().any(|p| p.screen.is_some()));
    receiver
        .watch_video(sender.snapshot().room.as_ref().unwrap().id)
        .unwrap()
}

fn share_window(a: &Engine, b: &Engine) -> std::sync::mpsc::Sender<()> {
    a.execute(Command::Create("屏幕测试".into())).unwrap();
    b.execute(Command::Join(a.share_invite().unwrap())).unwrap();
    wait(a, |r| r.stage == Stage::Connected);
    let (source, window) = test_source();
    a.execute(Command::StartScreen {
        source,
        system_audio: false,
    })
    .unwrap();
    wait(a, |r| r.share.screen.is_some());
    window
}

#[test]
#[ignore = "需要交互式 Windows 会话和 WGC"]
fn still_window_replays_keyframe_and_closes_without_more_frames() {
    let engine = Engine::new(NetworkConfig::loopback()).unwrap();
    engine.execute(Command::Create("静止窗口".into())).unwrap();
    let (source, window) = super::fixture::test_window(false);
    engine
        .execute(Command::StartScreen {
            source,
            system_audio: false,
        })
        .unwrap();
    wait(&engine, |r| r.share.screen.is_some());
    let id = engine.snapshot().room.as_ref().unwrap().id;
    // 首帧已经取走，重新预览时窗口没有继续绘制。
    for _ in 0..2 {
        let reader = engine.watch_video(id).unwrap();
        let frame = reader.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(frame.chunk.meta.key);
    }
    drop(window);
    wait(&engine, |r| r.share.screen.is_none());
}

#[test]
#[ignore = "需要交互式 Windows 会话、WGC 和硬件 H.264 编码器"]
fn window_through_udp() {
    let (device, queue) = super::tests::graphics();
    let a = Engine::new(NetworkConfig::loopback()).unwrap();
    let b = Engine::new(NetworkConfig::loopback()).unwrap();
    let _window = share_window(&a, &b);
    let remote = reader(&a, &b);
    let local = a
        .watch_video(a.snapshot().room.as_ref().unwrap().id)
        .unwrap();
    let preview = local.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(preview.chunk.meta.key);
    drop(local);
    let format = preview.screen.format;
    let (width, height) = (preview.chunk.meta.width, preview.chunk.meta.height);
    let target = TestTarget::new(&device, &queue, width as u32, height as u32);
    let mut decoder = Decoder::open(format).unwrap();
    let mut pixels = vec![];
    let mut bytes = 0;
    let mut frames = 0;
    let mut first = None;
    let start = Instant::now();
    while frames < 60 && start.elapsed() < Duration::from_secs(9) {
        let packet = remote.recv_timeout(Duration::from_secs(4)).unwrap();
        bytes += packet.chunk.data.len();
        first.get_or_insert_with(Instant::now);
        if decoder.decode(&packet.chunk, &mut pixels).unwrap() {
            target.render(&device, &pixels);
            frames += 1;
        }
    }
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    eprintln!(
        "WGC → H.264 → UDP → MF → wgpu {width}×{height}: {frames} 帧，压缩 {bytes} B，解码后每帧 {} B，首包起 {:?}",
        pixels.len(),
        first.unwrap().elapsed()
    );
    assert_eq!((width, height), (1920, 1080));
    assert_eq!(frames, 60);
    // 在中间行查找移动的黄色色块。UV 必须来自同一帧的色度平面，跳过底部填充行。
    let w = usize::from(width);
    let h = usize::from(height);
    let y = h / 2;
    let row = &pixels[y * w..(y + 1) * w];
    let x = row.iter().position(|v| *v > 165).unwrap() + 64;
    let uv = &pixels[w * h + y / 2 * w..];
    // 深蓝背景按 BT.709 有限范围换算后 Y 约为 59。亮度过低也应使测试失败。
    assert!((48..=70).contains(&row[16]) && uv[16] > 140 && uv[17] < 135);
    assert!(row[x] > 165 && uv[x & !1] < 80 && uv[x | 1] > 140);
    drop(remote);
    let again = reader(&a, &b);
    assert!(
        again
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .chunk
            .meta
            .key
    );
    a.execute(Command::StopScreen).unwrap();
    wait(&b, |r| r.members.iter().all(|p| p.screen.is_none()));
}
