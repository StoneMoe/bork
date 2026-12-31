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
