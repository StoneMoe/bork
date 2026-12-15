//! 开发用无窗口宿主。真实 UDP 回环，不使用公网服务或音频设备。
use bork_engine::{Command, Engine, NetworkConfig, Snapshot, Stage, Subscription};
use std::time::{Duration, Instant};

fn wait(subscription: &Subscription, check: impl Fn(&Snapshot) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let snapshot = subscription.snapshot();
        if check(&snapshot) {
            return;
        }
        let left = end.saturating_duration_since(Instant::now());
        assert!(
            subscription.wait(left).is_some(),
            "等待房间状态超时 {snapshot:?}"
        );
    }
}

fn main() -> Result<(), bork_engine::Error> {
    let a = Engine::new(NetworkConfig::loopback())?;
    let b = Engine::new(NetworkConfig::loopback())?;
    let first = a.subscribe(|| {});
    let second = b.subscribe(|| {});
    a.execute(Command::Create("回环测试".into()))?;
    b.execute(Command::SetNickname("乙".into()))?;
    b.execute(Command::Join(a.share_invite()?))?;
    let connected = |s: &Snapshot| s.room.as_ref().is_some_and(|r| r.stage == Stage::Connected);
    wait(&first, connected);
    wait(&second, connected);
    let id = first.snapshot().room.as_ref().unwrap().id;
    drop(first);
    b.execute(Command::SetCaptureMuted(true))?;
    b.execute(Command::SetPlaybackMuted(true))?;
    b.execute(Command::SetCaptureMuted(false))?;
    let restored = a.subscribe(|| {});
    wait(&restored, |s| {
        s.room.as_ref().is_some_and(|r| {
            r.id == id
                && r.members
                    .iter()
                    .any(|m| m.state.nickname() == "乙" && !m.state.muted && m.state.playback_muted)
        })
    });
    println!("已通过 UDP 回环互相认证，重建订阅后收到昵称和独立静音状态。");
    b.execute(Command::Leave)?;
    wait(&restored, |s| {
        s.room.as_ref().is_some_and(|r| r.members.is_empty())
    });
    a.execute(Command::Leave)?;
    println!("离房通知已送达。");
    Ok(())
}
