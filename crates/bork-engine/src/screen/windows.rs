use super::{quality::Quality, *};
use crate::{Profile, VideoMeta};
use bork_core::room::MAX_CHUNK;
use bork_media::{FRAME_SAMPLES, STEREO_SILENCE, SystemEncoder};
use bytes::Bytes;
use std::{
    ffi::c_void,
    io,
    sync::{Arc, Mutex},
    thread,
    time::Instant,
};
use tokio::sync::mpsc::{Receiver, Sender, channel};

type Raw = *mut c_void;
const SOFTWARE: u32 = 1;
const WARP: u32 = 2;
const DUPLICATION: u32 = 4;
const HEVC: u32 = 8;
const AV1: u32 = 16;

fn preferred(codecs: VideoCodecs) -> Profile {
    if codecs.supports(Profile::Av1) {
        Profile::Av1
    } else if codecs.supports(Profile::Hevc) {
        Profile::Hevc
    } else {
        Profile::Main
    }
}

#[repr(C)]
#[derive(Default)]
struct Info {
    width: u32,
    height: u32,
    codec: i32,
    path: u32,
    fallback_hr: i32,
    max_width: u32,
    fps: u32,
    bitrate: u32,
}

#[repr(C)]
#[derive(Default)]
struct Frame {
    data: *const u8,
    length: u32,
    width: u32,
    height: u32,
    timestamp: u64,
    duration: u32,
    key: i32,
    error_hr: i32,
}

unsafe extern "C" {
    fn bork_screen_video_capture_start(
        kind: i32,
        handle: usize,
        max_bytes: u32,
        max_width: u32,
        max_height: u32,
        full: i32,
        options: u32,
        info: *mut Info,
        status: *mut i32,
    ) -> Raw;
    fn bork_screen_video_capture_read(handle: Raw, frame: *mut Frame) -> i32;
    pub(super) fn bork_screen_video_bitrate(width: u32, height: u32, max_width: u32) -> u32;
    fn bork_screen_video_capture_set_limit(handle: Raw, bitrate: u32) -> i32;
    fn bork_screen_video_capture_force_key_frame(handle: Raw) -> i32;
    fn bork_screen_video_capture_stop(handle: Raw) -> i32;
    fn bork_screen_video_capture_destroy(handle: Raw);
    fn bork_screen_audio_capture_start(status: *mut i32) -> Raw;
    fn bork_screen_audio_capture_read(handle: Raw, data: *mut [f32; 2], count: u32) -> i32;
    fn bork_screen_audio_capture_stop(handle: Raw) -> i32;
    fn bork_screen_audio_capture_destroy(handle: Raw);
}

// COM 对象由创建它的线程读取并销毁。其他线程只能持锁发送停止或关键帧请求。
#[derive(Default)]
struct Handles {
    stopped: bool,
    codecs: VideoCodecs,
    quality: Quality,
    feedback: Option<Observation>,
    video: usize,
    audio: usize,
}

impl Handles {
    fn switch(&mut self, mut next: VideoCodecs) {
        // 等待升级期间，采集线程仍可能发现硬件不可用。
        next.remember_failures(self.codecs);
        let old = preferred(self.codecs);
        self.codecs = next;
        if old == preferred(next) {
            return;
        }
        tracing::info!(?old, next = ?preferred(next), "更换共享编码器");
        if self.video != 0 {
            unsafe {
                bork_screen_video_capture_stop(self.video as Raw);
            }
        }
    }
}

type Control = Arc<Mutex<Handles>>;

pub(super) struct Capture {
    handles: Control,
    events: Receiver<Signal>,
    sound: Receiver<Signal>,
    pending: Option<(tokio::time::Instant, VideoCodecs)>,
}

impl Capture {
    pub fn start(source: ScreenSource, system_audio: bool) -> io::Result<Self> {
        let handles = Control::default();
        let control = handles.clone();
        let (tx, events) = channel(3);
        let (audio_tx, sound) = channel(4);
        thread::Builder::new()
            .name("bork-screen".into())
            .spawn(move || {
                let result = video(&source, &control, &tx, system_audio.then_some(audio_tx));
                if let Err(error) = &result {
                    tracing::warn!(%error, "屏幕采集或编码失败");
                }
                let _ = tx.blocking_send(Signal::Ended(result.err()));
            })?;
        Ok(Self {
            handles,
            events,
            sound,
            pending: None,
        })
    }

    pub async fn next(&mut self) -> Signal {
        // 高频的系统声音不占用画面队列。视频线程结束时，即使声音仍有数据也要退出。
        loop {
            let change = async {
                if let Some((at, _)) = self.pending {
                    tokio::time::sleep_until(at).await;
                } else {
                    std::future::pending().await
                }
            };
            tokio::select! {
                Some(event) = self.sound.recv() => return event,
                event = self.events.recv() => return event.unwrap_or(Signal::Ended(None)),
                _ = change => {
                    let (_, next) = self.pending.take().unwrap();
                    self.handles.lock().unwrap().switch(next);
                }
            }
        }
    }

    pub fn set_codecs(&mut self, remote: Option<VideoCodecs>, local: Option<VideoCodecs>) {
        let mut next = remote
            .into_iter()
            .chain(local)
            .reduce(VideoCodecs::common)
            .unwrap_or_default();
        let mut h = self.handles.lock().unwrap();
        next.remember_failures(h.codecs);
        let active = preferred(h.codecs);
        if preferred(next) == active || next.failed(active) {
            // 播放器明确报告解码失败时不用等待其他探测结果。
            if next.failed(active) {
                tracing::warn!(?active, ?remote, ?local, next = ?preferred(next), "观看端拒绝当前格式，立即回退");
            } else if self.pending.is_some() {
                tracing::debug!(
                    ?active,
                    ?remote,
                    ?local,
                    "观看能力变化，取消待执行的编码切换"
                );
            }
            h.switch(next);
            self.pending = None;
        } else if self.pending.is_none_or(|(_, old)| old != next) {
            // 观看请求可能略早于播放器探测结果。短暂合并这两次变化，升级另等一秒避免反复重启。
            let delay = if next.supports(active) { 1200 } else { 150 };
            tracing::info!(?active, ?remote, ?local, next = ?preferred(next), wait_ms = delay,
                "共享编码协商，等待观看能力稳定");
            self.pending = Some((
                tokio::time::Instant::now() + Duration::from_millis(delay),
                next,
            ));
        }
    }

    pub fn adjust(&self, sample: Observation) -> Option<Duration> {
        let mut h = self.handles.lock().unwrap();
        h.feedback = Some(sample);
        h.quality.take_pause(&sample.feedback)
    }

    pub fn request_key(&self) {
        let h = self.handles.lock().unwrap();
        if h.video != 0 {
            unsafe {
                bork_screen_video_capture_force_key_frame(h.video as Raw);
            }
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let mut h = self.handles.lock().unwrap();
        h.stopped = true;
        unsafe {
            if h.video != 0 {
                bork_screen_video_capture_stop(h.video as Raw);
            }
            if h.audio != 0 {
                bork_screen_audio_capture_stop(h.audio as Raw);
            }
        }
    }
}

fn failure(status: i32) -> String {
    format!("HRESULT 0x{:08X}", status as u32)
}

enum End {
    Stopped,
    Restart,
    LargerWindow,
    Resize,
    EncoderFailed,
}

fn open_video(
    source: &ScreenSource,
    limit: (u32, u32),
    full: bool,
    options: u32,
) -> Result<(Raw, Info), String> {
    let mut info = Info::default();
    let mut status = 0;
    let handle = unsafe {
        bork_screen_video_capture_start(
            i32::from(source.kind == SourceKind::Window),
            source.handle,
            MAX_CHUNK as u32,
            limit.0,
            limit.1,
            i32::from(full),
            options,
            &mut info,
            &mut status,
        )
    };
    if handle.is_null() {
        return Err(failure(status));
    }
    Ok((handle, info))
}

#[derive(Default)]
struct Encoder {
    previous: Option<(Profile, (u32, u32))>,
    full: bool,
    h264: u32, // 换高级编码后仍记住 H.264 需要的兼容路径。
}

impl Encoder {
    fn open(
        &mut self,
        source: &ScreenSource,
        control: &Control,
        limit: (u32, u32),
        codec: Profile,
    ) -> Result<Option<(Raw, Info)>, String> {
        let options = match codec {
            Profile::Av1 => AV1,
            Profile::Hevc => HEVC,
            _ => self.h264,
        };
        let (handle, info) = match open_video(source, limit, self.full, options) {
            Err(error)
                if self
                    .previous
                    .is_some_and(|(last, old)| last == codec && limit > old) =>
            {
                tracing::warn!(%error, ?codec, requested = ?limit, "无法打开更高画质的编码器，退回上一档");
                control.lock().unwrap().quality.reject_upgrade();
                return Ok(None);
            }
            Err(error) if !codec.is_h264() => {
                tracing::warn!(?codec, %error, "无法启动硬件编码器，尝试下一种编码");
                control.lock().unwrap().codecs.reject(codec);
                return Ok(None);
            }
            result => result?,
        };
        if codec.is_h264() {
            self.h264 = info.path & (SOFTWARE | WARP);
        }
        let mut h = control.lock().unwrap();
        let changed = self.previous.is_some_and(|(last, _)| last != codec);
        h.quality.limit_encoder(info.max_width, changed);
        self.previous = Some((codec, h.quality.size()));
        Ok(Some((handle, info)))
    }
}

fn video(
    source: &ScreenSource,
    control: &Control,
    tx: &Sender<Signal>,
    mut audio: Option<Sender<Signal>>,
) -> Result<(), String> {
    let mut encoder = Encoder::default();
    loop {
        let (limit, codec) = {
            let h = control.lock().unwrap();
            if h.stopped {
                return Ok(());
            }
            (h.quality.size(), preferred(h.codecs))
        };
        let Some((handle, info)) = encoder.open(source, control, limit, codec)? else {
            continue;
        };
        tracing::info!(kind = ?source.kind, ?codec, requested = ?limit, width = info.width, height = info.height,
            capture = if info.path & DUPLICATION != 0 { "DXGI" } else { "WGC" },
            warp = info.path & WARP != 0, software = info.path & SOFTWARE != 0,
            base_fps = info.fps, base_bps = info.bitrate, fallback = format_args!("{:#010X}", info.fallback_hr),
            "开始采集共享画面");
        let result = read_video(handle, info, codec, control, tx, &mut audio);
        control.lock().unwrap().video = 0;
        unsafe {
            bork_screen_video_capture_destroy(handle);
        }
        if !codec.is_h264() && matches!(result, Err(_) | Ok(End::EncoderFailed)) {
            tracing::warn!(?codec, error = ?result.err(), "共享编码失败，尝试下一种编码");
            control.lock().unwrap().codecs.reject(codec);
            continue;
        }
        match result? {
            End::Stopped => return Ok(()),
            End::Restart => continue,
            End::LargerWindow => encoder.full = true,
            End::Resize => encoder.full = false,
            End::EncoderFailed => encoder.h264 |= SOFTWARE,
        }
    }
}

fn read_video(
    handle: Raw,
    info: Info,
    codec: Profile,
    control: &Control,
    tx: &Sender<Signal>,
    audio: &mut Option<Sender<Signal>>,
) -> Result<End, String> {
    let profile = match info.codec {
        0 => Profile::Baseline,
        1 => Profile::Main,
        2 => Profile::Hevc,
        3 => Profile::Av1,
        _ => return Err("无法识别共享编码器".into()),
    };
    {
        let mut h = control.lock().unwrap();
        if h.stopped || preferred(h.codecs) != codec {
            return Ok(End::Restart);
        }
        h.video = handle as usize;
        h.feedback = None;
    }
    let format = VideoFormat {
        profile,
        width: info.width as u16,
        height: info.height as u16,
    };
    if tx.blocking_send(Signal::Ready(format)).is_err() {
        return Ok(End::Stopped);
    }
    if let Some(audio) = audio.take() {
        start_audio(control, &audio);
    }
    send_frames(handle, &info, tx, control)
}

fn send_frames(
    handle: Raw,
    info: &Info,
    tx: &Sender<Signal>,
    control: &Control,
) -> Result<End, String> {
    let mut need_key = true;
    let mut oversized_key = false;
    let mut last_timestamp = None;
    let limit = control.lock().unwrap().quality.video_limit;
    if limit.is_some() {
        set_video_limit(handle, info, limit);
    }
    while !tx.is_closed() {
        let mut frame = Frame::default();
        match unsafe { bork_screen_video_capture_read(handle, &mut frame) } {
            0 => {}
            // stop_event 唤醒原生读取。回到循环后按当前状态退出或换编码器。
            1 => return Ok(End::Restart),
            2 => return Ok(End::LargerWindow),
            3 => {
                tracing::warn!(
                    hr = format_args!("{:#010X}", frame.error_hr),
                    "硬件编码中断"
                );
                return Ok(End::EncoderFailed);
            }
            code if code as u32 == 0x80070026 => {
                tracing::info!("共享来源已关闭");
                return Ok(End::Stopped);
            }
            code => return Err(failure(code)),
        }
        let oversized = frame.repeated_oversize(&mut oversized_key);
        // 编码器给出的 duration 是目标周期。用同一流内相邻画面的采集时间估计实际间隔。
        let capture_gap_us = last_timestamp
            .replace(frame.timestamp)
            .map(|last| frame.timestamp.saturating_sub(last));
        if resize(control, handle, info, &frame, oversized, capture_gap_us) {
            return Ok(End::Resize);
        }
        let sent = frame.try_send(tx, need_key);
        if sent && need_key {
            tracing::debug!(bytes = frame.length, "共享画面从关键帧开始发送");
        }
        // 超限和队列满都会丢帧。只在首次丢帧时请求关键帧。
        // 若关键帧也超限，等编码器的下一次定期请求，避免每帧都强制编码为关键帧。
        if !sent && !need_key {
            unsafe {
                bork_screen_video_capture_force_key_frame(handle);
            }
        }
        need_key = !sent;
    }
    Ok(End::Stopped)
}

fn set_video_limit(handle: Raw, info: &Info, limit: Option<u32>) {
    let status = unsafe { bork_screen_video_capture_set_limit(handle, limit.unwrap_or(0)) };
    let target_bps = limit.unwrap_or(info.bitrate).min(info.bitrate);
    let target_fps = if limit.is_some() { 25 } else { info.fps };
    if status != 0 {
        tracing::warn!(
            target_bps,
            target_fps,
            hr = format_args!("{status:#010X}"),
            "编码器未接受动态码率，已调整采样频率"
        );
    } else {
        tracing::info!(target_bps, target_fps, "应用共享编码目标");
    }
}

fn resize(
    control: &Control,
    handle: Raw,
    info: &Info,
    frame: &Frame,
    oversized: bool,
    capture_gap_us: Option<u64>,
) -> bool {
    let mut h = control.lock().unwrap();
    let sample = h.feedback.take();
    let previous = h.quality.size();
    let old_limit = h.quality.video_limit;
    let old_audio = h.quality.bitrate;
    let now = Instant::now();
    let visible = (frame.width, frame.height);
    let (reason, elapsed) = if oversized {
        h.quality.oversized(now, visible);
        ("连续两个关键帧超过单帧上限", Duration::ZERO)
    } else if let Some(sample) = sample {
        h.quality.observe(now, visible, sample.feedback)
    } else {
        return false;
    };
    let next = h.quality.size();
    let video_limit = h.quality.video_limit;
    let audio = h.quality.bitrate;
    let system_audio = h.audio != 0;
    let cooldown = h.quality.retry_in(now);
    let changed = previous != next || old_limit != video_limit || old_audio != audio;
    let report = h
        .quality
        .should_report(now, changed, sample.map_or(0, |s| s.copies));
    drop(h);
    if report {
        let pressure =
            !oversized && sample.is_some_and(|s| matches!(s.feedback, Feedback::Backlog { .. }));
        tracing::info!(
            reason, changed, ?previous, ?next, ?visible,
            old_limit_bps = ?old_limit, limit_bps = ?video_limit,
            system_audio, old_system_audio_bps = system_audio.then_some(old_audio),
            system_audio_bps = system_audio.then_some(audio),
            copies = sample.map(|s| s.copies), budget_bps = sample.and_then(Observation::budget_bps),
            queue_ms = sample.map(|s| s.queued.as_millis()), extra_rtt_ms = sample.map(|s| s.extra_rtt.as_millis()),
            expired_packets = sample.map(|s| s.expired),
            pressure_ms = pressure.then_some(elapsed.as_millis()),
            stable_ms = (!pressure && !oversized).then_some(elapsed.as_millis()),
            cooldown_ms = cooldown.as_millis(),
            target_frame_us = frame.duration, capture_gap_us, bytes = frame.length, key = frame.key != 0,
            "共享画质决策"
        );
    }
    if previous != next {
        return true;
    }
    if old_limit != video_limit {
        set_video_limit(handle, info, video_limit);
    }
    false
}

impl Frame {
    fn repeated_oversize(&self, previous: &mut bool) -> bool {
        if self.key == 0 {
            return false;
        }
        let large = self.length as usize > MAX_CHUNK;
        std::mem::replace(previous, large) && large
    }

    fn try_send(&self, tx: &Sender<Signal>, need_key: bool) -> bool {
        if need_key && self.key == 0 {
            return false;
        }
        if self.length as usize > MAX_CHUNK {
            tracing::warn!(
                bytes = self.length,
                key = self.key != 0,
                "共享画面超过单帧上限，等待关键帧"
            );
            return false;
        }
        let sent = tx.try_send(Signal::Frame(self.copy())).is_ok();
        if !sent && !need_key {
            tracing::warn!("采集队列已满，等待关键帧");
        }
        sent
    }

    fn copy(&self) -> VideoChunk {
        // 指针在下一次 read 前有效。网络扇出和预览共享这一次拷贝。
        let payload = unsafe { std::slice::from_raw_parts(self.data, self.length as usize) };
        VideoChunk {
            data: Bytes::copy_from_slice(payload),
            meta: VideoMeta {
                key: self.key != 0,
                width: self.width as u16,
                height: self.height as u16,
                timestamp: self.timestamp,
                duration: self.duration,
            },
        }
    }
}

#[test]
fn oversized_frame_and_its_dependents_are_skipped() {
    let (tx, mut rx) = channel(1);
    let data = vec![1u8; MAX_CHUNK + 1];
    let mut frame = Frame {
        data: data.as_ptr(),
        length: data.len() as u32,
        ..Default::default()
    };
    assert!(!frame.try_send(&tx, false));
    frame.length = 10;
    assert!(!frame.try_send(&tx, true));
    frame.key = 1;
    assert!(frame.try_send(&tx, true));
    assert!(matches!(rx.try_recv(), Ok(Signal::Frame(chunk)) if chunk.meta.key));
}

#[test]
fn only_consecutive_oversized_keys_trigger_reduction() {
    let mut frame = Frame {
        width: 1600,
        height: 900,
        key: 1,
        length: MAX_CHUNK as u32 + 1,
        ..Default::default()
    };
    let mut previous = false;
    assert!(!frame.repeated_oversize(&mut previous));
    frame.key = 0;
    assert!(!frame.repeated_oversize(&mut previous));
    frame.key = 1;
    assert!(frame.repeated_oversize(&mut previous));
    frame.length = MAX_CHUNK as u32;
    assert!(!frame.repeated_oversize(&mut previous));
    frame.length += 1;
    assert!(!frame.repeated_oversize(&mut previous));
    assert!(frame.repeated_oversize(&mut previous));
}

fn start_audio(control: &Control, tx: &Sender<Signal>) {
    let ctl = control.clone();
    let events = tx.clone();
    let result = thread::Builder::new()
        .name("bork-system-sound".into())
        .spawn(move || {
            if let Err(e) = audio(&ctl, &events) {
                let _ = events.blocking_send(Signal::AudioFailed(e));
            }
        });
    if let Err(e) = result {
        let _ = tx.blocking_send(Signal::AudioFailed(e.to_string()));
    }
}

fn audio(control: &Control, tx: &Sender<Signal>) -> Result<(), String> {
    let mut result = 0;
    let handle = unsafe { bork_screen_audio_capture_start(&mut result) };
    if handle.is_null() {
        return Err(failure(result));
    }
    let stopped = {
        let mut h = control.lock().unwrap();
        h.audio = handle as usize;
        h.stopped
    };
    let result = if stopped {
        Ok(())
    } else {
        read_audio(handle, control, tx)
    };
    control.lock().unwrap().audio = 0;
    unsafe {
        bork_screen_audio_capture_destroy(handle);
    }
    result
}

fn read_audio(handle: Raw, control: &Control, tx: &Sender<Signal>) -> Result<(), String> {
    let mut encoder = SystemEncoder::new().map_err(|e| e.to_string())?;
    if tx.blocking_send(Signal::AudioReady).is_err() {
        return Ok(());
    }
    let mut bitrate = SystemEncoder::BITRATE;
    let mut frame = STEREO_SILENCE;
    let mut timestamp = 0u32;
    while !tx.is_closed() {
        match unsafe {
            bork_screen_audio_capture_read(handle, frame.as_mut_ptr(), FRAME_SAMPLES as u32)
        } {
            0 => {}
            1 => return Ok(()),
            error => return Err(failure(error)),
        }
        let target = control.lock().unwrap().quality.bitrate;
        if target != bitrate {
            encoder.set_bitrate(target).map_err(|e| e.to_string())?;
            bitrate = target;
            tracing::info!(bitrate, "调整共享系统声音码率");
        }
        if let Some(data) = encoder.encode(&frame).map_err(|e| e.to_string())? {
            let deadline = Instant::now() + Duration::from_millis(20);
            let _ = tx.try_send(Signal::Audio {
                timestamp,
                data,
                deadline,
            });
        }
        timestamp = timestamp.wrapping_add(FRAME_SAMPLES as u32);
    }
    Ok(())
}
