use super::{Pressed, PttError};
use ashpd::desktop::{
    Session,
    global_shortcuts::{Activated, GlobalShortcuts, NewShortcut},
};
use futures_util::StreamExt;
use tokio::sync::watch;

const SHORTCUT: &str = "push-to-talk";
const UNAVAILABLE: PttError = PttError::Unavailable;

pub(super) async fn listen(code: &str, tx: &watch::Sender<Pressed>) -> Result<(), PttError> {
    let trigger = trigger(code).ok_or(PttError::InvalidKey)?;
    let portal = GlobalShortcuts::new().await.map_err(|_| UNAVAILABLE)?;
    let session = portal
        .create_session(Default::default())
        .await
        .map_err(|_| UNAVAILABLE)?;
    // 在连接失效、拒绝权限和用户离房时都关闭 Portal 会话，避免旧按键影响下一次通话。
    let result = tokio::select! {
        _ = tx.closed() => Ok(()),
        result = listen_session(&portal, &session, &trigger, tx) => result,
    };
    let _ = session.close().await;
    result
}

async fn bind(
    portal: &GlobalShortcuts,
    session: &Session<GlobalShortcuts>,
    trigger: &str,
) -> Result<(), PttError> {
    let shortcut = NewShortcut::new(SHORTCUT, "Bork · Push to talk").preferred_trigger(trigger);
    let request = portal
        .bind_shortcuts(session, &[shortcut], None, Default::default())
        .await
        .map_err(|_| UNAVAILABLE)?;
    let bindings = request.response().map_err(|_| UNAVAILABLE)?;
    if !bindings.shortcuts().iter().any(|s| s.id() == SHORTCUT) {
        return Err(UNAVAILABLE);
    }
    Ok(())
}

async fn listen_session(
    portal: &GlobalShortcuts,
    session: &Session<GlobalShortcuts>,
    trigger: &str,
    tx: &watch::Sender<Pressed>,
) -> Result<(), PttError> {
    // 两条订阅同时就绪时 select 无法还原先后顺序，可能把松开处理成最后一次按下。
    let mut events = portal
        .receive_all_signals()
        .await
        .map_err(|_| UNAVAILABLE)?;
    let mut closed = session.receive_closed().await.map_err(|_| UNAVAILABLE)?;
    bind(portal, session, trigger).await?;
    // 新旧会话可能短暂共用一条 D-Bus 连接。ashpd 用对象路径序列化 Session。
    let path = serde_json::to_value(session).map_err(|_| UNAVAILABLE)?;
    loop {
        let signal = tokio::select! {
            _ = closed.next() => return Err(UNAVAILABLE),
            signal = events.next() => signal.ok_or(UNAVAILABLE)?,
        };
        let down = match signal.header().member().map(|m| m.as_str()) {
            Some("Activated") => true,
            Some("Deactivated") => false,
            _ => continue,
        };
        // 两个信号的参数相同，均为会话路径、快捷键 ID、时间戳和选项。
        let event = signal
            .body()
            .deserialize::<Activated>()
            .map_err(|_| UNAVAILABLE)?;
        if event.shortcut_id() == SHORTCUT && event.session_handle().as_str() == path {
            let _ = tx.send_replace(Ok(down));
        }
    }
}

fn trigger(code: &str) -> Option<String> {
    if let Some(key) = code
        .strip_prefix("Key")
        .or_else(|| code.strip_prefix("Digit"))
        && key.len() == 1
    {
        return Some(key.to_ascii_lowercase());
    }
    if code
        .strip_prefix('F')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=12).contains(&n))
    {
        return Some(code.to_owned());
    }
    Some(
        match code {
            "Backquote" => "grave",
            "Minus" => "minus",
            "Equal" => "equal",
            "Backspace" => "BackSpace",
            "Tab" => "Tab",
            "BracketLeft" => "bracketleft",
            "BracketRight" => "bracketright",
            "Backslash" => "backslash",
            "Semicolon" => "semicolon",
            "Quote" => "apostrophe",
            "Enter" => "Return",
            "Comma" => "comma",
            "Period" => "period",
            "Slash" => "slash",
            "Space" => "space",
            "IntlBackslash" => "less",
            "Insert" => "Insert",
            "Home" => "Home",
            "PageUp" => "Page_Up",
            "Delete" => "Delete",
            "End" => "End",
            "PageDown" => "Page_Down",
            "ArrowLeft" => "Left",
            "ArrowRight" => "Right",
            "ArrowUp" => "Up",
            "ArrowDown" => "Down",
            "NumpadDivide" => "KP_Divide",
            "NumpadMultiply" => "KP_Multiply",
            "NumpadSubtract" => "KP_Subtract",
            "NumpadAdd" => "KP_Add",
            "NumpadEnter" => "KP_Enter",
            "NumpadDecimal" => "KP_Decimal",
            "Numpad0" => "KP_0",
            "Numpad1" => "KP_1",
            "Numpad2" => "KP_2",
            "Numpad3" => "KP_3",
            "Numpad4" => "KP_4",
            "Numpad5" => "KP_5",
            "Numpad6" => "KP_6",
            "Numpad7" => "KP_7",
            "Numpad8" => "KP_8",
            "Numpad9" => "KP_9",
            _ => return None,
        }
        .into(),
    )
}
