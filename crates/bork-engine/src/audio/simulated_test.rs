use super::*;
use bork_media::{Encoder, FRAME_SAMPLES};
use callback::Recording;

pub(super) fn recording(timestamp: u32, gates: &Gates) -> Recording {
    // 恒定纯音会被 Opus 的 DTX 当作背景声。周期性改变音高和音量，保持连续发声。
    let frame = timestamp / FRAME_SAMPLES as u32;
    let pitch = 2. + ((frame / 11) % 4) as f32;
    let gain = 0.11 + 0.015 * (frame % 10) as f32;
    let samples = std::array::from_fn(|i| {
        let phase = std::f32::consts::TAU * i as f32 / FRAME_SAMPLES as f32;
        gain * ((phase * pitch).sin() + 0.4 * (phase * 7.).sin())
    });
    Recording {
        samples,
        timestamp,
        generation: gates.generation(),
        at: crate::now(),
    }
}

/// 按模拟时钟每 10 ms 采集一次，跳过设备和音频线程，沿用实际编码和组包策略。
pub(crate) struct Speaker {
    audio: Audio,
    encoder: Encoder,
}

impl Speaker {
    pub fn new() -> Self {
        let state = MemberState::new("voice", false, false).unwrap();
        Self {
            audio: Audio::open(Mode::Off, &AudioSettings::default(), &state).unwrap(),
            encoder: Encoder::voice().unwrap(),
        }
    }

    pub fn start(&mut self) {
        self.audio.set_voice_targets(true);
    }

    pub fn feedback(
        &mut self,
        feedback: VoiceFeedback,
        constrained: bool,
    ) -> Option<Input<'static>> {
        self.audio.voice_feedback(feedback, constrained);
        // 恢复单帧时，和 Audio::next 一样立即发出正在等合包的帧。
        if self.audio.rate.paired() {
            return None;
        }
        let held = self.audio.held.take()?;
        self.audio.input(held)
    }

    pub fn kbps(&self) -> u8 {
        self.audio.rate.encoder_kbps()
    }

    pub fn capture(&mut self, index: u32) -> Option<Input<'static>> {
        let mut inbox = self.audio.inbox.lock().unwrap();
        if !inbox.voice_targets {
            return None;
        }
        if let Some(kbps) = inbox.voice_kbps.take() {
            self.encoder.set_voice_rate(kbps).unwrap();
        }
        drop(inbox);
        let mic = recording(index.wrapping_mul(FRAME_SAMPLES as u32), &self.audio.gates);
        let data = self.encoder.encode(&mic.samples).unwrap()?;
        let frame = Encoded::new(&mic, data);
        let packet = self.audio.packet(frame, self.audio.rate.paired())?;
        self.audio.input(packet)
    }
}
