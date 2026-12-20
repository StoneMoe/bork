use super::*;
use crate::{Profile, VideoMeta};
use bork_core::room::MAX_CHUNK;
use bork_media::{Encoder, FRAME_SAMPLES, SILENCE};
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
    fn bork_screen_audio_capture_read(handle: Raw, data: *mut f32, count: u32) -> i32;
    fn bork_screen_audio_capture_stop(handle: Raw) -> i32;
    fn bork_screen_audio_capture_destroy(handle: Raw);
}

// COM 对象由创建它的线程读取并销毁。其他线程只能持锁发送停止或关键帧请求。
#[derive(Default)]
struct Handles {
    stopped: bool,
    video: usize,
    audio: usize,
}

type Control = Arc<Mutex<Handles>>;

pub(super) struct Capture {
    handles: Control,
    pub events: Receiver<Signal>,
}

impl Capture {
    pub fn start(source: ScreenSource, system_audio: bool) -> io::Result<Self> {
        let handles = Control::default();
        let control = handles.clone();
        let (tx, events) = channel(6);
        thread::Builder::new()
            .name("bork-screen".into())
            .spawn(move || {
                let result = video(&source, &control, &tx, system_audio);
                if let Err(error) = &result {
                    tracing::warn!(%error, "屏幕采集或编码失败");
                }
                let _ = tx.blocking_send(Signal::Ended(result.err()));
            })?;
        Ok(Self { handles, events })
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

fn video(
    source: &ScreenSource,
    control: &Control,
    tx: &Sender<Signal>,
    system_audio: bool,
) -> Result<(), String> {
    let kind = i32::from(source.kind == SourceKind::Window);
    for full in [0, 1] {
        let mut info = Info::default();
        let mut status = 0;
        let handle = unsafe {
            bork_screen_video_capture_start(
                kind,
                source.handle,
                MAX_CHUNK as u32,
                2560,
                1440,
                full,
                &mut info,
                &mut status,
            )
        };
        if handle.is_null() {
            return Err(failure(status));
        }
        tracing::info!(kind = ?source.kind, width = info.width, height = info.height, "开始采集共享画面");
        let result = read_video(handle, info, control, tx, system_audio && full == 0);
        control.lock().unwrap().video = 0;
        unsafe {
            bork_screen_video_capture_destroy(handle);
        }
        if !result? || control.lock().unwrap().stopped {
            return Ok(());
        }
    }
    Err("capture size changed".into())
}

fn read_video(
    handle: Raw,
    info: Info,
    control: &Control,
    tx: &Sender<Signal>,
    initial: bool,
) -> Result<bool, String> {
    {
        let mut h = control.lock().unwrap();
        if h.stopped {
            return Ok(false);
        }
        h.video = handle as usize;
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
        return Ok(false);
    }
    if initial {
        start_audio(control, tx);
    }
    send_frames(handle, tx)
}

fn send_frames(handle: Raw, tx: &Sender<Signal>) -> Result<bool, String> {
    let mut need_key = true;
    while !tx.is_closed() {
        let mut frame = Frame::default();
        match unsafe { bork_screen_video_capture_read(handle, &mut frame) } {
            0 => {}
            1 => return Ok(false),
            2 => return Ok(true),
            code if code as u32 == 0x80070026 => {
                tracing::info!("共享来源已关闭");
                return Ok(false);
            }
            code => return Err(failure(code)),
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
    Ok(false)
}

impl Frame {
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
        read_audio(handle, tx)
    };
    control.lock().unwrap().audio = 0;
    unsafe {
        bork_screen_audio_capture_destroy(handle);
    }
    result
}

fn read_audio(handle: Raw, tx: &Sender<Signal>) -> Result<(), String> {
    let mut encoder = Encoder::system().map_err(|e| e.to_string())?;
    if tx.blocking_send(Signal::AudioReady).is_err() {
        return Ok(());
    }
    let mut frame = SILENCE;
    let mut timestamp = 0u32;
    while !tx.is_closed() {
        match unsafe {
            bork_screen_audio_capture_read(handle, frame.as_mut_ptr(), FRAME_SAMPLES as u32)
        } {
            0 => {}
            1 => return Ok(()),
            error => return Err(failure(error)),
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
