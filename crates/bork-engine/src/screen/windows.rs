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

#[repr(C)]
#[derive(Default)]
struct Info {
    width: u32,
    height: u32,
    codec: i32,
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
}

unsafe extern "C" {
    fn bork_screen_video_capture_start(
        kind: i32,
        handle: usize,
        max_bytes: u32,
        max_width: u32,
        max_height: u32,
        full: i32,
        info: *mut Info,
        status: *mut i32,
    ) -> Raw;
    fn bork_screen_video_capture_read(handle: Raw, frame: *mut Frame) -> i32;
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
    quality: Quality,
    feedback: Option<Feedback>,
    video: usize,
    audio: usize,
}

type Control = Arc<Mutex<Handles>>;

pub(super) struct Capture {
    handles: Control,
    events: Receiver<Signal>,
    sound: Receiver<Signal>,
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
        })
    }

    pub async fn next(&mut self) -> Signal {
        // 高频的系统声音不占用画面队列。视频线程结束时，即使声音仍有数据也要退出。
        tokio::select! {
            Some(event) = self.sound.recv() => event,
            event = self.events.recv() => event.unwrap_or(Signal::Ended(None)),
        }
    }

    pub fn adjust(&self, feedback: Feedback) -> bool {
        let mut h = self.handles.lock().unwrap();
        let pause = h.quality.should_pause(&feedback);
        h.feedback = Some(feedback);
        pause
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
    LargerWindow,
    Resize,
}

fn open_video(source: &ScreenSource, limit: (u32, u32), full: bool) -> Result<(Raw, Info), String> {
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
            &mut info,
            &mut status,
        )
    };
    if handle.is_null() {
        return Err(failure(status));
    }
    Ok((handle, info))
}

fn video(
    source: &ScreenSource,
    control: &Control,
    tx: &Sender<Signal>,
    mut audio: Option<Sender<Signal>>,
) -> Result<(), String> {
    let mut previous = None;
    let mut full = false;
    loop {
        let limit = control.lock().unwrap().quality.size();
        let (handle, info) = match open_video(source, limit, full) {
            Err(error) if previous.is_some_and(|old| limit > old) => {
                tracing::warn!(%error, "无法打开更高画质的编码器，退回上一档");
                control.lock().unwrap().quality.reject_upgrade();
                continue;
            }
            result => result?,
        };
        previous = Some(limit);
        tracing::info!(kind = ?source.kind, width = info.width, height = info.height, "开始采集共享画面");
        let result = read_video(handle, info, control, tx, audio.take());
        control.lock().unwrap().video = 0;
        unsafe {
            bork_screen_video_capture_destroy(handle);
        }
        if control.lock().unwrap().stopped {
            return Ok(());
        }
        match result? {
            End::Stopped => return Ok(()),
            End::LargerWindow => full = true,
            End::Resize => full = false,
        }
    }
}

fn read_video(
    handle: Raw,
    info: Info,
    control: &Control,
    tx: &Sender<Signal>,
    audio: Option<Sender<Signal>>,
) -> Result<End, String> {
    {
        let mut h = control.lock().unwrap();
        if h.stopped {
            return Ok(End::Stopped);
        }
        h.video = handle as usize;
        h.feedback = None;
    }
    let format = VideoFormat {
        profile: if info.codec == 0 {
            Profile::Baseline
        } else {
            Profile::Main
        },
        width: info.width as u16,
        height: info.height as u16,
    };
    if tx.blocking_send(Signal::Ready(format)).is_err() {
        return Ok(End::Stopped);
    }
    if let Some(audio) = audio {
        start_audio(control, &audio);
    }
    send_frames(handle, tx, control)
}

fn send_frames(handle: Raw, tx: &Sender<Signal>, control: &Control) -> Result<End, String> {
    let mut need_key = true;
    let mut oversized_key = false;
    while !tx.is_closed() {
        let mut frame = Frame::default();
        match unsafe { bork_screen_video_capture_read(handle, &mut frame) } {
            0 => {}
            1 => return Ok(End::Stopped),
            2 => return Ok(End::LargerWindow),
            code if code as u32 == 0x80070026 => {
                tracing::info!("共享来源已关闭");
                return Ok(End::Stopped);
            }
            code => return Err(failure(code)),
        }
        let oversized = frame.repeated_oversize(&mut oversized_key);
        if resize(control, (frame.width, frame.height), oversized) {
            return Ok(End::Resize);
        }
        let sent = frame.try_send(tx, need_key);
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

fn resize(control: &Control, visible: (u32, u32), oversized: bool) -> bool {
    let mut h = control.lock().unwrap();
    let feedback = h.feedback.take();
    let previous = h.quality.size();
    if oversized {
        h.quality.oversized(visible);
    } else if let Some(feedback) = feedback {
        h.quality.observe(Instant::now(), visible, feedback);
    }
    let (width, height) = h.quality.size();
    if previous == (width, height) {
        return false;
    }
    tracing::info!(width, height, oversized, "调整屏幕共享编码上限");
    true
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
            tracing::warn!(bytes = self.length, "共享画面超过单帧上限，等待关键帧");
            return false;
        }
        tx.try_send(Signal::Frame(self.copy())).is_ok()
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
