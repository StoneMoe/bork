//! 只记录 Bork 自己的事件。第三方 HTTP 和设备日志可能含 Tracker 查询参数或本机路径。
use std::{
    collections::VecDeque,
    io::{self, Write},
    sync::{Mutex, Once},
};
use tracing_subscriber::{filter::Targets, prelude::*};

const MAX_EVENTS: usize = 1024;
const MAX_EVENT_BYTES: usize = 1024;

struct RecentLog(Mutex<VecDeque<Box<str>>>);
static LOG: RecentLog = RecentLog(Mutex::new(VecDeque::new()));

impl Write for &RecentLog {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // tracing 的 fmt 层用一次 write_all 提交一条格式化好的 UTF-8 事件。
        let text = str::from_utf8(bytes).map_err(io::Error::other)?.trim_end();
        let entry = if text.len() > MAX_EVENT_BYTES {
            let end = text.floor_char_boundary(MAX_EVENT_BYTES - '…'.len_utf8());
            format!("{}…", &text[..end]).into_boxed_str()
        } else {
            Box::from(text)
        };
        let mut events = self.0.lock().unwrap();
        if events.len() == MAX_EVENTS {
            events.pop_front();
        }
        events.push_back(entry);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn init_logging() {
    // 移动宿主可在同一进程中重建 Client。只安装一次订阅，保留此前的事件。
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let filter = Targets::new().with_target("bork", tracing::Level::TRACE);
        let layer = tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(|| &LOG)
            .with_filter(filter);
        tracing_subscriber::registry().with(layer).init();
        tracing::info!("启动 Bork");
    });
}

pub(crate) fn append_to(report: &mut String) {
    report.push_str("\n\nRecent events\n");
    for event in LOG.0.lock().unwrap().iter() {
        report.push_str(event);
        report.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_oldest_and_truncates_at_utf8_boundaries() {
        let log = RecentLog(Mutex::new(VecDeque::new()));
        for i in 0..MAX_EVENTS {
            (&log).write_all(i.to_string().as_bytes()).unwrap();
        }
        let long = "中文".repeat(MAX_EVENT_BYTES);
        (&log).write_all(long.as_bytes()).unwrap();
        let events = log.0.lock().unwrap();
        assert_eq!(events.len(), MAX_EVENTS);
        assert_eq!(&*events[0], "1");
        let last = events.back().unwrap();
        assert!(last.len() <= MAX_EVENT_BYTES && last.ends_with('…'));
    }
}
