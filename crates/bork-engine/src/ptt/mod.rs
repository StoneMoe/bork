//! 只在用户启用按键说话并处于房间内时查询指定按键。订阅不依赖窗口或绘制循环。
use crate::Preferences;
use tokio::sync::watch;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PttError {
    InvalidKey,
    InputMonitoring,
    Unavailable,
    Disconnected,
}

pub(super) type Pressed = Result<bool, PttError>;

#[derive(Default)]
pub(crate) struct Listener {
    state: Option<watch::Receiver<Pressed>>,
}

impl Listener {
    pub fn start(preferences: &Preferences, native: bool) -> Self {
        if !preferences.ptt || !native {
            return Self::default();
        }
        let code = preferences.ptt_key.clone();
        let (tx, state) = watch::channel(Ok(false));
        tokio::spawn(async move {
            if let Err(message) = listen(&code, &tx).await {
                let _ = tx.send(Err(message));
            }
        });
        Self { state: Some(state) }
    }

    pub async fn next(&mut self) -> Pressed {
        let Some(rx) = self.state.as_mut() else {
            return std::future::pending().await;
        };
        let result = if rx.changed().await.is_ok() {
            *rx.borrow_and_update()
        } else {
            Err(PttError::Disconnected)
        };
        if result.is_err() {
            self.state = None;
        }
        result
    }
}

#[cfg(any(windows, target_os = "macos"))]
async fn listen(code: &str, tx: &watch::Sender<Pressed>) -> Result<(), PttError> {
    #[cfg(windows)]
    let down = windows::watch(code)?;
    #[cfg(target_os = "macos")]
    let down = macos::watch(code)?;
    // 刚绑定时该键可能还没有松开。必须等用户再次按下才开放麦克风。
    let mut previous = down();
    let mut interval = tokio::time::interval(std::time::Duration::from_millis(8));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = tx.closed() => return Ok(()),
            _ = interval.tick() => {
                let pressed = down();
                if pressed != previous {
                    previous = pressed;
                    let _ = tx.send_replace(Ok(pressed));
                }
            },
        }
    }
}

#[cfg(target_os = "linux")]
use linux::listen;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
async fn listen(_: &str, _: &watch::Sender<Pressed>) -> Result<(), PttError> {
    Err(PttError::Unavailable)
}
