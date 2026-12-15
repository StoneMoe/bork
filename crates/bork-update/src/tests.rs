use super::*;
use std::io::Write;

// 由与发布端相同的 Node Ed25519 接口签署，样本只包含内容为 Bork 的四字节 Windows 文件。
const PAYLOAD: &str = r#"{"format":"moe.iii.bork/update/v1","version":"1.10.0","assets":{"bork.exe":{"size":4,"sha256":"2eee4075df2d42b9836bb863c5e48edea8fa91a0d4f4d22f470bbe7f35525bed"}}}"#;
const SIGNATURE: &str = "290483e2989b74223207ee115469daac21baa3a47eda5dc6ca6233ec2e985c1993188aaea27c534b1432c7615ad6e57f624cb9b04a410c7160c37be1960f9003";
const KEY: &str = "7bcce6f569d6c8544b9a7bbddbc1e3f6b0e2d7221af3dfc9c2f60097878e6488";

fn envelope(payload: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({"payload":payload, "signature":SIGNATURE})).unwrap()
}

fn channel() -> Channel {
    Channel {
        current: stable("1.9.0").unwrap(),
        key: hex32(KEY).unwrap(),
        target: Target::Windows,
    }
}

#[test]
fn only_newer_signed_native_release_is_accepted() {
    let mut source = channel();
    let bytes = envelope(PAYLOAD);
    assert!(source.verify(&bytes).unwrap().is_some());
    assert!(
        source
            .verify(&envelope(&PAYLOAD.replace("1.10", "2.10")))
            .is_err()
    );
    source.target = Target::Android;
    assert!(source.verify(&bytes).is_err());
    source.target = Target::Windows;
    for installed in ["1.10.0", "2.0.0"] {
        source.current = stable(installed).unwrap();
        assert!(source.verify(&bytes).unwrap().is_none());
    }
    source.key[0] ^= 1;
    assert!(source.verify(&bytes).is_err());
}

#[test]
fn changed_file_never_reaches_installer() {
    let release = channel().verify(&envelope(PAYLOAD)).unwrap().unwrap();
    assert!(!release.matches(&b"Bor"[..]));
    assert!(!release.matches(&b"Bork!"[..]));
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(b"Bork").unwrap();
    let mut staged = transport::verify_file(&release, file).unwrap();
    staged.write_all(b"B0rk").unwrap();
    assert!(transport::verify_file(&release, staged).is_err());
}
