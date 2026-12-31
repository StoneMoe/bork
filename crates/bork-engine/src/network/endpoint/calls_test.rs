//! 用虚拟时间重放弱网实验。按毫秒批处理网络事件，保留真实的组包、调速、加密和解码。
#[path = "../../../../bork-core/tests/support/files.rs"]
mod files;
#[path = "wan_test.rs"]
mod wan;

use super::{BULK, Endpoint};
use crate::{audio::Speaker, now};
use bork_core::{Invite, protocol::PeerId, room::*};
use bork_media::{Encoder, FRAME_SAMPLES, Mixer};
use bytes::Bytes;
use files::TestFiles;
use std::{collections::BTreeMap, io, net::SocketAddr, time::Duration};
use wan::Wan;

const WARMUP_MS: u64 = 10_000;
const FRAME_MS: u64 = bork_media::FRAME_MS as u64;
const NORMAL_KBPS: u64 = 6000;
const LIMITED_KBPS: u64 = 192;
const MIB: usize = 1 << 20;
const FILE: TransferId = TransferId([7; 16]);

pub(super) type Packets = Vec<(usize, SocketAddr, Bytes)>;

pub(super) fn send(
    captured: &mut Option<Packets>,
    priority: usize,
    to: SocketAddr,
    packet: &Bytes,
    udp: impl FnOnce() -> io::Result<usize>,
) -> io::Result<usize> {
    let Some(packets) = captured else {
        return udp();
    };
    packets.push((priority, to, packet.clone()));
    Ok(packet.len())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    Clean,
    Loss,
    Recovery(u64), // 每人的上行带宽，单位 kbps。
    Swarm,
}

// 每个收听方向独立计量，避免其他人正常的声音掩盖一名听众的缺口。
#[derive(Default)]
struct Track {
    mixer: Mixer,
    delays: Vec<u64>,
    gap: u64,
    longest: u64,
    quiet: u64,
}

impl Track {
    fn play(&mut self, ms: u64) {
        let before = self.mixer.stats();
        let pcm = self.mixer.mix(now(), false);
        let after = self.mixer.stats();
        assert_eq!(after.decode_errors, 0);
        if ms < WARMUP_MS {
            return;
        }
        // 持续有声信号。原实验将低于 −50 dBFS 的声音视为近静音。
        self.quiet = if bork_media::rms(pcm.as_flattened()) < 0.003_162 {
            self.quiet + FRAME_MS
        } else {
            0
        };
        assert!(self.quiet < 40, "{ms} ms 时连续 40 ms 近静音");
        // 只计成功解码的周期。尝试带内纠错不能证明后包确实带了纠错数据。
        if after.decoded > before.decoded {
            let frame = after.last_timestamp / FRAME_SAMPLES as u32;
            self.delays.push(ms - u64::from(frame) * FRAME_MS);
            self.gap = 0;
        } else {
            self.gap += FRAME_MS;
            self.longest = self.longest.max(self.gap);
        }
    }
}

fn address(id: usize) -> SocketAddr {
    ([127, 0, 0, 1], 3000 + id as u16).into()
}

struct Peer {
    id: usize,
    room: Room,
    endpoint: Endpoint,
    speaker: Speaker,
    tracks: BTreeMap<PeerId, Track>,
    actions: Vec<Action>,
}

impl Peer {
    fn new(id: usize) -> Self {
        let invite = Invite::new("弱网", [11; 32]).unwrap();
        let peer = PeerId::from_bytes([id as u8 + 1; 16]).unwrap();
        let mut endpoint = Endpoint::bind(([127, 0, 0, 1], 0).into()).unwrap();
        endpoint.captured = Some(Vec::new());
        let mut room = Room::new(&invite, peer, [id as u8; 32], now());
        let mut actions = vec![];
        for other in 0..id {
            let hint = Hint {
                address: address(other),
                source: Source::Local,
                ttl: Duration::from_secs(20),
            };
            room.handle(now(), Input::Hint(hint), &mut actions);
        }
        Self {
            id,
            room,
            endpoint,
            speaker: Speaker::new(),
            tracks: BTreeMap::new(),
            actions,
        }
    }

    fn input(&mut self, input: Input<'_>) {
        self.room.handle(now(), input, &mut self.actions);
    }

    fn dispatch(&mut self, files: &mut TestFiles) {
        while !self.actions.is_empty() {
            for action in std::mem::take(&mut self.actions) {
                match action {
                    Action::Send {
                        to,
                        packet,
                        delivery,
                    } => self.endpoint.enqueue(to, packet, delivery),
                    Action::FileIo(id, job) => {
                        if let Some(result) = files.run(self.id, id, job) {
                            self.input(Input::File(id, result));
                        }
                    }
                    Action::Audio(p) => self
                        .tracks
                        .entry(p.source)
                        .or_default()
                        .mixer
                        .add(now(), p)
                        .unwrap(),
                    Action::VoiceTargets(true) => self.speaker.start(),
                    Action::VoiceFeedback(feedback) => self.feedback(feedback),
                    Action::Changed => {}
                    _ => panic!("成员 {} 失联或产生意外事件", self.id),
                }
            }
        }
        // 和 Active::dispatch 一样，处理完当前批次就发送。心跳与采集在同一毫秒到期时，
        // 等到采集后再发送会让每轮心跳都排在语音后面，持续高估上行排队时间。
        self.endpoint.probe_upload(&mut self.room);
        self.endpoint.flush();
    }

    fn feedback(&mut self, feedback: VoiceFeedback) {
        if self.endpoint.audio_active()
            && let Some(tail) = self
                .speaker
                .feedback(feedback, self.endpoint.bulk_constrained())
        {
            self.input(tail);
        }
    }

    fn step(&mut self, ms: u64, files: &mut TestFiles, wan: &mut Wan) {
        if self.endpoint.prepare_bulk(&mut self.room) <= now() {
            self.input(Input::Tick);
        }
        self.dispatch(files);
        if ms.is_multiple_of(FRAME_MS) {
            if let Some(mic) = self.speaker.capture((ms / FRAME_MS) as u32) {
                self.input(mic);
                self.dispatch(files);
            }
            for track in self.tracks.values_mut() {
                track.play(ms);
            }
        }
        let packets = self.endpoint.captured.as_mut().unwrap();
        for (priority, to, data) in packets.drain(..) {
            wan.send(ms, self.id, usize::from(to.port() - 3000), priority, data);
        }
    }

    fn file(&mut self, cmd: FileCommand) {
        self.room
            .file_command(now(), cmd, &mut self.actions)
            .unwrap();
    }

    fn completed(&self) -> bool {
        self.room
            .transfers()
            .any(|t| t.id == FILE && t.status == FileStatus::Completed)
    }
}

struct Call {
    peers: Vec<Peer>,
    wan: Wan,
    files: TestFiles,
    ms: u64,
}

impl Call {
    async fn start(scenario: Scenario, seed: u64, n: usize) -> Self {
        eprintln!("{scenario:?}，{n} 人，种子 {seed}");
        let mut call = Self {
            peers: (0..n).map(Peer::new).collect(),
            wan: Wan::new(scenario, seed, n),
            files: TestFiles::default(),
            ms: 0,
        };
        if scenario == Scenario::Swarm {
            call.run_until(WARMUP_MS - 1000).await;
            call.files = TestFiles::new(2 * MIB);
            call.peers[0].file(FileCommand::Offer {
                id: FILE,
                peer: None,
                sent_at: 1,
                name: "样本".into(),
            });
        }
        call.run_until(WARMUP_MS).await;
        call.wan.bulk_bytes.fill(0);
        call
    }

    fn check_connections(&self) {
        for peer in &self.peers {
            let connected = peer
                .room
                .members()
                .filter(|p| p.rtt.is_some() && p.path.direct())
                .count();
            assert_eq!(
                connected,
                self.peers.len() - 1,
                "成员 {} 在 {} ms 未全员直连",
                peer.id,
                self.ms
            );
        }
    }

    fn step(&mut self) {
        while let Some((from, to, data)) = self.wan.receive(self.ms) {
            self.peers[to].input(Input::Packet {
                from: address(from),
                data: &data,
            });
        }
        for peer in &mut self.peers {
            peer.step(self.ms, &mut self.files, &mut self.wan);
        }
    }

    async fn run_until(&mut self, end: u64) {
        while self.ms < end {
            self.step();
            self.ms += 1;
            tokio::time::advance(Duration::from_millis(1)).await;
        }
    }

    // 切换上行和开始计量放在同一处。已入队的包保留原定的发送时间。
    async fn at_uplink(&mut self, kbps: u64, duration_ms: u64) -> Quality {
        eprintln!("每人上行 {kbps} kbps，观察 {duration_ms} ms");
        self.wan.scenario = Scenario::Recovery(kbps);
        self.measure(duration_ms).await
    }

    fn assert_limited(&self) {
        for peer in &self.peers {
            assert!(
                peer.speaker.kbps() < Encoder::DEFAULT_KBPS,
                "成员 {} 在持续限速后仍未降档",
                peer.id
            );
        }
    }

    // 不重建编解码器和播放缓冲。将限速和恢复分开统计，避免长时间稳定播放掩盖短时退化。
    async fn measure(&mut self, duration_ms: u64) -> Quality {
        let start = self.ms;
        let mut last_limited_ms = 0;
        let mut rates = vec![0u64; self.peers.len()];
        while self.ms - start < duration_ms {
            self.run_until(self.ms + FRAME_MS).await;
            self.check_connections();
            for (peer, total) in self.peers.iter().zip(&mut rates) {
                let rate = peer.speaker.kbps();
                *total += u64::from(rate);
                if rate < Encoder::DEFAULT_KBPS {
                    last_limited_ms = self.ms - start;
                }
            }
            if !self.files.data.is_empty() && self.peers[1..].iter().all(Peer::completed) {
                break;
            }
        }
        let cycles = (self.ms - start) / FRAME_MS;
        let kbps = rates.into_iter().min().unwrap() as f64 / cycles as f64;
        self.quality(cycles, kbps, last_limited_ms)
    }

    fn quality(&mut self, cycles: u64, kbps: f64, last_limited_ms: u64) -> Quality {
        let mut p95 = 0;
        let mut gap = 0;
        let mut worst = 0;
        let mut missed = 0;
        let n = self.peers.len();
        for peer in &mut self.peers {
            assert_eq!(peer.tracks.len(), n - 1);
            for track in peer.tracks.values_mut() {
                let len = track.delays.len();
                assert!(len > 0, "没有解码出语音");
                let missing = cycles - len as u64;
                missed += missing;
                worst = worst.max(missing);
                let rank = (len * 95).div_ceil(100) - 1;
                p95 = p95.max(*track.delays.select_nth_unstable(rank).1);
                // 保留连续缺口的长度。下一段首帧也缺失时才把它计入下一段。
                gap = gap.max(std::mem::take(&mut track.longest));
                track.delays.clear();
            }
        }
        let loss = 100. * missed as f64 / (cycles as usize * n * (n - 1)) as f64;
        let worst = 100. * worst as f64 / cycles as f64;
        eprintln!(
            "  最差方向 P95 {p95} ms，缺帧率 {loss:.3}%（最差 {worst:.3}%），最长缺口 {gap} ms，发言者中最低的平均目标码率 {kbps:.1} kbps"
        );
        assert!(gap <= 80);
        Quality {
            p95,
            loss,
            worst,
            kbps,
            last_limited_ms,
        }
    }
}

struct Quality {
    p95: u64,             // 各收听方向中最高的 P95，单位 ms。
    loss: f64,            // 全部播放周期的缺帧百分比。
    worst: f64,           // 单个方向的最高缺帧百分比。
    kbps: f64,            // 每名发言者在本段的平均编码目标，取最低值。
    last_limited_ms: u64, // 本段内最后一次有人低于日常码率的时刻，始终满速时为零。
}

#[tokio::test(start_paused = true)]
async fn daily_call_recovers_random_loss() {
    let mut call = Call::start(Scenario::Loss, 2683, 2).await;
    let q = call.measure(3000).await;
    // 短样本只拦截明显退化。专项测试用多个长样本检查低缺帧率。
    assert!(q.p95 <= 100 && q.worst <= 2.);
}

mod weak_network {
    use super::*;

    #[tokio::test(start_paused = true)]
    #[ignore = "四人通话，使用 make test-network"]
    async fn stable_call() {
        let mut call = Call::start(Scenario::Clean, 53, 4).await;
        let q = call.measure(5000).await;
        assert!(q.p95 <= 60 && q.loss == 0. && q.last_limited_ms == 0);
    }

    #[tokio::test(start_paused = true)]
    #[ignore = "四人通话，使用 make test-network"]
    async fn random_loss() {
        // 沿用原来 20% 随机丢包实验的三组种子，缩短每轮时长，给逐路尾部留出余量。
        for seed in [2683, 4001, 7919] {
            let mut call = Call::start(Scenario::Loss, seed, 4).await;
            let q = call.measure(72_000).await;
            assert!(q.p95 <= 100 && q.loss <= 0.5 && q.worst <= 1.);
        }
    }

    async fn limited_call(seed: u64) -> (Call, Quality) {
        let mut call = Call::start(Scenario::Recovery(NORMAL_KBPS), seed, 4).await;
        let initial = call.measure(5_000).await;
        assert_eq!(initial.last_limited_ms, 0, "限速前未稳定在日常码率");
        let low = call.at_uplink(LIMITED_KBPS, 21_000).await;
        assert!(low.p95 <= 200 && low.worst <= 10.);
        call.assert_limited();
        (call, low)
    }

    #[tokio::test(start_paused = true)]
    #[ignore = "四人通话，使用 make test-network"]
    async fn bandwidth_recovery() {
        for seed in [53, 97, 173] {
            let (mut call, _) = limited_call(seed).await;
            let normal = call.at_uplink(NORMAL_KBPS, 104_000).await;
            let recovered = normal.last_limited_ms;
            eprintln!("  上行恢复后 {recovered} ms 全员稳定在日常码率");
            assert!(normal.p95 <= 100 && normal.worst <= 3.);
            // 三组种子约需 54～60 秒。给心跳到达时刻的波动留出余量，仍能发现多等一轮限速观察期的回归。
            assert!(recovered <= 70_000);
        }
    }

    #[tokio::test(start_paused = true)]
    #[ignore = "四人通话，使用 make test-network"]
    async fn fluctuating_bandwidth() {
        const SWITCH_MS: u64 = 20_000;
        const DROP_MS: u64 = 2_000;
        let (mut call, mut low) = limited_call(53).await;
        for round in 1..=2 {
            eprintln!("第 {round} 轮");
            let high = call.at_uplink(NORMAL_KBPS, SWITCH_MS).await;
            assert!(high.p95 <= 100 && high.worst <= 2.);
            assert!(high.kbps > low.kbps, "上行恢复后仍停在窄带档");

            // 提速过快时，缺帧集中在再次降速后的头两秒，整轮平均值会掩盖这个缺口。
            let drop = call.at_uplink(LIMITED_KBPS, DROP_MS).await;
            assert!(drop.loss <= 12. && drop.worst <= 20.);
            eprintln!("持续限速");
            low = call.measure(SWITCH_MS - DROP_MS).await;
            assert!(low.p95 <= 150 && low.loss <= 1.5 && low.worst <= 3.);
            call.assert_limited();
        }
    }

    #[tokio::test(start_paused = true)]
    #[ignore = "四人通话，使用 make test-network"]
    async fn partial_bandwidth_recovery() {
        let (mut call, _) = limited_call(53).await;
        // 320 kbps 接近三路单帧语音的总开销。接近满速后才容易反复排队。
        let ramp = call.at_uplink(320, 70_000).await;
        assert!(ramp.p95 <= 100 && ramp.worst <= 2.);
        // 三组种子实测 P95 均为 90 ms。限制延迟的同时，确保各发言者没有一直停在窄带档。
        eprintln!("继续观察 20 秒");
        let steady = call.measure(20_000).await;
        assert!(steady.p95 <= 110 && steady.worst <= 2. && steady.kbps >= 30.);
    }

    #[tokio::test(start_paused = true)]
    #[ignore = "四人通话，使用 make test-network"]
    async fn concurrent_downloads() {
        for seed in [53, 97, 173] {
            let mut call = Call::start(Scenario::Swarm, seed, 4).await;
            for peer in &mut call.peers[1..] {
                peer.file(FileCommand::Accept(FILE));
            }
            let q = call.measure(45_000).await;
            assert!(q.p95 <= 100 && q.loss <= 3. && q.worst <= 5.);
            assert!(
                call.peers[1..].iter().all(Peer::completed),
                "45 秒内未全部保存"
            );
            for peer in &call.peers[1..] {
                call.files.assert_complete(peer.id, FILE);
            }

            // 原实验九轮中位数为 29.66 秒、3.10 MiB 和 55%。同时限制耗时和原发送者负担。
            let elapsed = call.ms - WARMUP_MS;
            let bytes = call.wan.bulk_bytes;
            let total = bytes.iter().sum::<u64>();
            let origin = bytes[0] as f64 / MIB as f64;
            let relayed = 100. * (total - bytes[0]) as f64 / total as f64;
            eprintln!("  全部保存 {elapsed} ms，原发送者 {origin:.2} MiB，接力 {relayed:.1}%");
            assert!(origin <= 4.2 && relayed >= 40.);
        }
    }
}
