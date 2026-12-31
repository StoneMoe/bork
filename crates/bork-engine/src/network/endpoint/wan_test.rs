//! 每个成员的所有目标共用同一条上行。虚拟时钟按毫秒推进，排队和传播按微秒计算。
use super::{BULK, NORMAL_KBPS, Scenario, WARMUP_MS};
use bytes::Bytes;
use std::{cmp::Reverse, collections::BinaryHeap};

const WARMUP: u64 = WARMUP_MS * 1000;
const PERIOD: u64 = 8_000_000;

fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[derive(Default)]
struct Uplink {
    ready: u64,
    seed: u64,
    bucket: u64,
    ordinal: [u64; BULK + 1],
}

impl Uplink {
    // 每 100 ms 按包的类别独立取样，文件重传不推进语音的随机序列。
    fn sample(&mut self, now: u64, priority: usize) -> u64 {
        let bucket = now / 100_000;
        if self.bucket != bucket {
            self.bucket = bucket;
            self.ordinal.fill(0);
        }
        let seq = self.ordinal[priority];
        self.ordinal[priority] += 1;
        mix(self.seed ^ (bucket << 32) ^ ((priority as u64) << 24) ^ seq)
    }

    fn lost(&self, scenario: Scenario, now: u64, sample: u64) -> bool {
        let draw = (sample >> 32) % 10_000;
        match scenario {
            // 给握手留一秒，让自适应保护在正式计量前就能收到丢包反馈。
            Scenario::Loss => now >= 1_000_000 && draw < 2000,
            Scenario::Recovery(_) => now >= WARMUP && draw < 50,
            Scenario::Swarm if now >= WARMUP => {
                let active = now - WARMUP;
                let start = 500_000 + mix(self.seed ^ (active / PERIOD) ^ 0x89eb_b5b7) % 7_000_000;
                draw < 60 || (start..start + 25_000).contains(&(active % PERIOD))
            }
            _ => false,
        }
    }
}

fn enqueue(ready: &mut u64, now: u64, bytes: u64, kbps: u64, depth: u64) -> Option<u64> {
    let end = now.max(*ready) + (bytes * 8000).div_ceil(kbps);
    if end - now > depth {
        return None;
    }
    *ready = end;
    Some(end)
}

// 事件按到期时间排列。需要限制下行时，先按传播结束的顺序进入接收者的队列。
type Arrival = Reverse<(u64, bool, usize, usize, Bytes)>;

pub(super) struct Wan {
    pub(super) scenario: Scenario,
    up: Vec<Uplink>,
    down: Vec<u64>,
    arrivals: BinaryHeap<Arrival>,
    pub(super) bulk_bytes: Vec<u64>,
}

impl Wan {
    pub(super) fn new(scenario: Scenario, seed: u64, n: usize) -> Self {
        let up = (1..=n as u64)
            .map(|id| Uplink {
                seed: mix(seed.wrapping_add(id.wrapping_mul(0x9e37_79b9_7f4a_7c15))),
                ..Uplink::default()
            })
            .collect();
        Self {
            scenario,
            up,
            down: vec![0; n],
            arrivals: BinaryHeap::new(),
            bulk_bytes: vec![0; n],
        }
    }

    fn rate(&self, from: usize, start: u64) -> u64 {
        match self.scenario {
            Scenario::Swarm => match (start + from as u64 * 1_600_000) % PERIOD {
                0..2_000_000 => 6000,
                2_000_000..3_600_000 => 4000,
                3_600_000..5_200_000 => 1500,
                5_200_000..6_600_000 => 4000,
                _ => 5000,
            },
            Scenario::Recovery(kbps) => kbps,
            _ => NORMAL_KBPS,
        }
    }

    pub(super) fn send(&mut self, ms: u64, from: usize, to: usize, priority: usize, data: Bytes) {
        let now = ms * 1000;
        let bytes = data.len() as u64 + 28; // IPv4 和 UDP 包头。
        let rate = self.rate(from, now.max(self.up[from].ready));
        let link = &mut self.up[from];
        let sample = link.sample(now, priority);
        let (delay, depth) = match self.scenario {
            Scenario::Swarm => (29_000 + sample % 12_001, 90_000),
            Scenario::Recovery(_) => (33_000 + sample % 4_001, 100_000),
            _ => (35_000, 100_000),
        };
        // 溢出时没有占用上行，随机丢失和中断期间发出的包仍需计入。
        let Some(end) = enqueue(&mut link.ready, now, bytes, rate, depth) else {
            return;
        };
        if priority == BULK {
            self.bulk_bytes[from] += bytes;
        }
        if !link.lost(self.scenario, now, sample) {
            let down = self.scenario != Scenario::Swarm;
            self.arrivals
                .push(Reverse((end + delay, down, from, to, data)));
        }
    }

    pub(super) fn receive(&mut self, ms: u64) -> Option<(usize, usize, Bytes)> {
        while let Some(Reverse((at, ..))) = self.arrivals.peek() {
            if *at > ms * 1000 {
                break;
            }
            let Reverse((at, down, from, to, data)) = self.arrivals.pop().unwrap();
            if !down {
                return Some((from, to, data));
            }
            let bytes = data.len() as u64 + 28;
            if let Some(end) = enqueue(&mut self.down[to], at, bytes, NORMAL_KBPS, 100_000) {
                self.arrivals.push(Reverse((end, false, from, to, data)));
            }
        }
        None
    }
}
