use crate::{Error, Gain, PcmFrame, SAMPLE_RATE, SILENCE, echo::Echo};
use bytes::Bytes;
use nnnoiseless::DenoiseState;
use opus::{Application, Bitrate, Channels};

pub struct Encoder {
    codec: opus::Encoder,
}

impl Encoder {
    pub fn voice() -> Result<Self, Error> {
        let mut codec = opus::Encoder::new(SAMPLE_RATE as u32, Channels::Mono, Application::Voip)?;
        codec.set_bitrate(Bitrate::Bits(24_000))?;
        codec.set_complexity(5)?;
        codec.set_vbr(true)?;
        codec.set_vbr_constraint(true)?;
        codec.set_inband_fec(true)?;
        codec.set_packet_loss_perc(5)?;
        codec.set_dtx(true)?;
        Ok(Self { codec })
    }

    pub fn system() -> Result<Self, Error> {
        let mut codec = opus::Encoder::new(SAMPLE_RATE as u32, Channels::Mono, Application::Audio)?;
        codec.set_bitrate(Bitrate::Bits(64_000))?;
        codec.set_complexity(5)?;
        codec.set_vbr_constraint(true)?;
        Ok(Self { codec })
    }

    pub fn encode(&mut self, frame: &PcmFrame) -> Result<Option<Bytes>, Error> {
        let mut buffer = [0; 1151];
        let n = self.codec.encode_float(frame, &mut buffer)?;
        if n == 0 || self.codec.get_in_dtx()? {
            return Ok(None);
        }
        Ok(Some(Bytes::copy_from_slice(&buffer[..n])))
    }

    pub fn reset(&mut self) -> Result<(), Error> {
        self.codec.reset_state()
    }
}

#[derive(Default)]
pub struct Processing {
    gain: Gain,
    echo: Option<Echo>,
    noise: Option<Box<DenoiseState<'static>>>,
}

impl Processing {
    pub fn configure(&mut self, cancel_echo: bool, reduce_noise: bool) {
        if cancel_echo != self.echo.is_some() {
            self.echo = cancel_echo.then(Echo::new);
        }
        if reduce_noise != self.noise.is_some() {
            self.noise = reduce_noise.then(DenoiseState::new);
        }
    }

    pub fn process(&mut self, mic: &mut PcmFrame, reference: &PcmFrame, input_gain: u16) {
        // 先用原始采集信号估计回声，避免调高增益后削波或重新学习回声路径。
        if let Some(echo) = &mut self.echo {
            echo.process(mic, reference);
        }
        self.gain.apply(mic, input_gain.min(200) as f32 * 0.01);
        if let Some(noise) = &mut self.noise {
            let input = mic.map(|v| v.clamp(-1., 1.) * 32768.);
            let mut output = SILENCE;
            noise.process_frame(&mut output, &input);
            *mic = output.map(|s| (s / 32768.).clamp(-1., 1.));
        }
    }
}
