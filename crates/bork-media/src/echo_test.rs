use super::*;

#[test]
fn a_louder_near_voice_does_not_seed_a_new_echo_path() {
    let mut echo = Echo::new();
    let near = std::array::from_fn(|i| 0.2 * (i as f32 * 0.041).sin());
    let played = near.map(|v| v * 0.5);
    // 相关性持续到达学习门槛时，也不应突然减去半个近端信号。
    for _ in 0..3 {
        let mut capture = near;
        echo.process(&mut capture, &played);
        assert_eq!(capture, near);
    }
}

#[test]
fn removes_delayed_echo_without_suppressing_unrelated_speech() {
    let mut seed = 21_u32;
    let mut noise = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed as i32) as f32 * 1e-10
    };
    let reference = (0..100 * N).map(|_| noise()).collect::<Vec<_>>();
    // 第二个延迟只差一个采样就满 80 ms，反射声还会跨到下一个分块。
    for delay in [7 * N + 113, 8 * N - 1] {
        let mut echo = Echo::new();
        let mut ratio = 0.;
        for i in 9..100 {
            let start = i * N;
            let output = reference[start..start + N].try_into().unwrap();
            let mut capture = std::array::from_fn(|j| {
                let at = start - delay + j;
                reference[at] * 0.4 - reference[at - 165] * 0.2
            });
            let before = energy(&capture);
            echo.process(&mut capture, output);
            if i >= 80 {
                ratio += energy(&capture) / before / 20.;
            }
        }
        assert!(
            ratio < 0.02,
            "延迟 {delay} 个采样，残余回声功率占比 {ratio}"
        );
        let mut capture = std::array::from_fn(|_| noise());
        let original = capture;
        echo.process(&mut capture, &SILENCE);
        assert_eq!(capture, original);
    }
}
