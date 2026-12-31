use super::*;

#[test]
fn early_voice_feedback_counts_only_observed_gaps_and_allows_reordering() {
    let mut streams = Streams::default();
    let source = PeerId::from_bytes([1; 16]).unwrap();
    let key = (source, *source.as_bytes(), VOICE);
    let now = Instant::now();
    // 半途入房。收齐第一轮之前也要报告空缺，最近八包仍有乱序余量。
    streams.record(key, 31, now);
    streams.record(key, 42, now);
    let first = streams.voice_loss(source, now);
    assert_eq!(first.missing, 3);
    assert!(first.clustered);
    streams.record(key, 32, now);
    streams.record(key, 40, now);
    let pair = streams.voice_loss(source, now);
    assert_eq!(pair.missing, 2);
    assert!(pair.clustered);
    // 补齐中间的包。缺包数相同，但两个空缺已不相邻。
    streams.record(key, 34, now);
    streams.record(key, 43, now);
    let separate = streams.voice_loss(source, now);
    assert_eq!(separate.missing, 2);
    assert!(!separate.clustered);
    assert_eq!(
        streams.voice_loss(source, now + Duration::from_secs(1)),
        VoiceLoss::default()
    );
}
