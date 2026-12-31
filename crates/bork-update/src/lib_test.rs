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

#[test]
fn stale_or_unavailable_primary_does_not_hide_a_signed_update() {
    let release = channel().verify(&envelope(PAYLOAD)).unwrap().unwrap();
    let previous = stable(&release.version);
    let selected = transport::select_release(previous.clone(), |url| {
        if url.contains("github.com") {
            return Ok(None);
        }
        Ok(Some(release.clone()))
    });
    assert_eq!(selected.unwrap().unwrap().version, release.version);
    assert!(transport::select_release(previous, |_| Ok(None)).is_err());

    let selected = transport::select_release(None, |url| {
        if url.contains("github.com") {
            return Err(());
        }
        Ok(url.contains("bork-dl2.").then(|| release.clone()))
    });
    assert_eq!(selected.unwrap().unwrap().version, release.version);
}

#[test]
fn fallback_discards_truncated_and_tampered_packages() {
    let release = channel().verify(&envelope(PAYLOAD)).unwrap().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let urls = ["short", "changed", "valid"].map(String::from);
    let get = |url: &str| match url {
        "short" => Ok(&b"Bor"[..]),
        "changed" => Ok(&b"B0rk"[..]),
        "valid" => Ok(&b"Bork"[..]),
        _ => Err(()),
    };
    let download = |sources: &[String]| {
        transport::download_from(sources, &release, dir.path(), |_| {}, get, |_, _, _| false)
    };
    assert!(download(&urls[..2]).is_err());
    assert!(release.matches(download(&urls).unwrap()));
}

#[test]
fn retry_slow_sources_once_in_original_order() {
    let release = channel().verify(&envelope(PAYLOAD)).unwrap().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let urls = ["first", "second", "offline"].map(String::from);
    let mut attempts = Vec::new();
    let file = transport::download_from(
        &urls,
        &release,
        dir.path(),
        |_| {},
        |url| {
            attempts.push(url.to_owned());
            match url {
                "first" => Ok(&b"B0rk"[..]),
                "second" => Ok(&b"Bork"[..]),
                _ => Err(()),
            }
        },
        |_, _, _| true,
    )
    .unwrap();
    assert_eq!(attempts, ["first", "second", "offline", "first", "second"]);
    assert!(release.matches(file));
}
