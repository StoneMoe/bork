use crate::{Error, Gain, PcmFrame, SAMPLE_RATE, SILENCE, StereoFrame, echo::Echo};
use bork_core::protocol::MEDIA_PAYLOAD;
use bytes::Bytes;
use nnnoiseless::DenoiseState;
use opus::{Application, Bitrate, Channels};

pub struct Encoder {
    codec: opus::Encoder,
}

impl Encoder {
    pub const DEFAULT_KBPS: u8 = 48;

    pub fn voice() -> Result<Self, Error> {
        let mut codec = opus::Encoder::new(SAMPLE_RATE as u32, Channels::Mono, Application::Voip)?;
        codec.set_complexity(5)?;
        codec.set_vbr(true)?;
        codec.set_vbr_constraint(true)?;
        codec.set_inband_fec(true)?;
        codec.set_dtx(true)?;
        let mut voice = Self { codec };
        voice.set_voice_rate(Self::DEFAULT_KBPS)?;
        Ok(voice)
    }

    pub fn set_voice_rate(&mut self, kbps: u8) -> Result<(), Error> {
        // 短帧低码率时，沿用 5% 的丢包预期可能使 Opus 不再提供带内纠错。
        let loss = match kbps {
            Self::DEFAULT_KBPS => 5,
            ..=21 => 15,
            _ => 10,
        };
        self.codec
            .set_bitrate(Bitrate::Bits(i32::from(kbps) * 1000))?;
        self.codec.set_packet_loss_perc(loss)
    }

    pub fn encode(&mut self, frame: &PcmFrame) -> Result<Option<Bytes>, Error> {
        encode(&mut self.codec, frame)
    }

    pub fn reset(&mut self) -> Result<(), Error> {
        self.codec.reset_state()
    }
}

/// 将相邻的 10 ms 麦克风帧封装成一个包。Opus 模式或带宽不同的帧不能合并。
pub fn pack_voice(frames: &[&[u8]]) -> Option<Bytes> {
    if !(2..=crate::MAX_VOICE_FRAMES).contains(&frames.len()) {
        return None;
    }
    let mut out = [0; MEDIA_PAYLOAD];
    let mut rp = opus::Repacketizer::new().ok()?;
    let mut packet = rp.begin();
    for frame in frames {
        packet.cat(frame).ok()?;
    }
    if packet.get_nb_frames() != frames.len() {
        return None;
    }
    let n = packet.out(&mut out).ok()?;
    Some(Bytes::copy_from_slice(&out[..n]))
}

pub struct SystemEncoder {
    codec: opus::Encoder,
    silent: bool,
}

impl SystemEncoder {
    pub const BITRATE: i32 = 144_000;

    pub fn new() -> Result<Self, Error> {
        // 共享音乐和游戏音效不依赖语音纠错。CELT 的前瞻为 2.5 ms，保留 10 ms 的发包周期。
        let mut codec =
            opus::Encoder::new(SAMPLE_RATE as u32, Channels::Stereo, Application::LowDelay)?;
        codec.set_bitrate(Bitrate::Bits(Self::BITRATE))?;
        codec.set_complexity(5)?;
        codec.set_vbr_constraint(true)?;
        Ok(Self {
            codec,
            silent: true,
        })
    }

    pub fn set_bitrate(&mut self, bits_per_second: i32) -> Result<(), Error> {
        self.codec.set_bitrate(Bitrate::Bits(bits_per_second))
    }

    pub fn encode(&mut self, frame: &StereoFrame) -> Result<Option<Bytes>, Error> {
        // 仅跳过连续的全零帧。首帧静音仍携带前一帧的尾音，微弱的脚步声也应保留。
        let silent = frame.as_flattened().iter().all(|v| *v == 0.);
        if std::mem::replace(&mut self.silent, silent) && silent {
            return Ok(None);
        }
        encode(&mut self.codec, frame.as_flattened())
    }
}

fn encode(codec: &mut opus::Encoder, samples: &[f32]) -> Result<Option<Bytes>, Error> {
    let mut buffer = [0; MEDIA_PAYLOAD];
    let n = codec.encode_float(samples, &mut buffer)?;
    if n == 0 || codec.get_in_dtx()? {
        return Ok(None);
    }
    Ok(Some(Bytes::copy_from_slice(&buffer[..n])))
}

#[derive(Default)]
pub struct Processing {
    gain: Gain,
    echo: Option<Echo>,
    noise: Option<Box<DenoiseState<'static>>>,
}

impl Processing {
    // PTT 松开后不保留含麦克风样本的降噪窗口。扬声器和房间的回声路径没有变。
    pub fn reset_capture(&mut self) {
        self.gain = Gain::default();
        self.noise = None;
    }

    pub fn playback_only(&mut self, reference: &PcmFrame) {
        if let Some(echo) = &mut self.echo {
            echo.playback_only(reference);
        }
    }

    pub fn configure(&mut self, cancel_echo: bool, reduce_noise: bool) {
        if cancel_echo != self.echo.is_some() {
            self.echo = cancel_echo.then(Echo::new);
        }
        if reduce_noise != self.noise.is_some() {
            self.noise = reduce_noise.then(DenoiseState::new);
        }
    }

    /// 返回输入或增益后的信号是否触及满量程，便于在降噪后仍能提示用户。
    pub fn process(&mut self, mic: &mut PcmFrame, reference: &PcmFrame, input_gain: u16) -> bool {
        let mut clipped = false;
        for v in mic.iter_mut() {
            clipped |= v.abs() >= 0.999;
            *v = if v.is_finite() { v.clamp(-1., 1.) } else { 0. };
        }
        // 先用原始采集信号估计回声，避免调高增益后削波或重新学习回声路径。
        if let Some(echo) = &mut self.echo {
            echo.process(mic, reference);
        }
        // 输入提升到 200% 时也保留波形，避免把削平的声音送给所有听众。
        clipped |= self.gain.apply(
            mic.as_chunks_mut::<1>().0,
            input_gain.min(200) as f32 * 0.01,
            0.999,
        );
        if let Some(noise) = &mut self.noise {
            let input = mic.map(|v| v * 32768.);
            let mut output = SILENCE;
            noise.process_frame(&mut output, &input);
            *mic = output.map(|s| (s / 32768.).clamp(-1., 1.));
        }
        clipped
    }
}
