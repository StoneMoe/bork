use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use data_encoding::HEXLOWER;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, io::Read};

#[derive(Debug, Clone, Copy)]
pub enum Target {
    Windows,
    Linux,
    Mac,
    Android,
    Ios,
}

impl Target {
    pub(super) fn filename(self) -> &'static str {
        match self {
            Self::Windows => "bork.exe",
            Self::Linux => "bork-linux-x86_64",
            Self::Mac => "Bork-macos-arm64.zip",
            Self::Android => "Bork.apk",
            Self::Ios => "Bork-ios-unsigned.ipa",
        }
    }
}

#[derive(Deserialize)]
struct Envelope {
    payload: String,
    signature: String,
}

#[derive(Deserialize)]
struct Manifest {
    format: String,
    version: String,
    assets: HashMap<String, Asset>,
}

#[derive(Deserialize)]
struct Asset {
    size: u64,
    sha256: String,
}

#[derive(Clone)]
pub(super) struct Release {
    pub version: String,
    pub size: u64,
    hash: [u8; 32],
}

pub(super) fn stable(text: &str) -> Option<Version> {
    let v = Version::parse(text).ok()?;
    (v.pre.is_empty() && v.build.is_empty()).then_some(v)
}

pub(super) fn hex32(value: &str) -> Option<[u8; 32]> {
    HEXLOWER.decode(value.as_bytes()).ok()?.try_into().ok()
}

pub(super) struct Channel {
    pub current: Version,
    pub key: [u8; 32],
    pub target: Target,
}

impl Channel {
    // 签名覆盖版本、平台、文件名和摘要的原始 UTF-8 字节。验签前不解释内层 JSON。
    pub fn verify(&self, bytes: &[u8]) -> Result<Option<Release>, ()> {
        let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| ())?;
        let sig = HEXLOWER
            .decode(envelope.signature.as_bytes())
            .map_err(|_| ())?;
        UnparsedPublicKey::new(&ED25519, self.key)
            .verify(envelope.payload.as_bytes(), &sig)
            .map_err(|_| ())?;
        let mut manifest: Manifest = serde_json::from_str(&envelope.payload).map_err(|_| ())?;
        if manifest.format != "moe.iii.bork/update/v1" {
            return Err(());
        }
        if stable(&manifest.version).ok_or(())? <= self.current {
            return Ok(None);
        }
        let asset = manifest.assets.remove(self.target.filename()).ok_or(())?;
        if !(1..=256 * 1024 * 1024).contains(&asset.size) {
            return Err(());
        }
        Ok(Some(Release {
            version: manifest.version,
            size: asset.size,
            hash: hex32(&asset.sha256).ok_or(())?,
        }))
    }
}

impl Release {
    pub fn matches(&self, mut reader: impl Read) -> bool {
        let mut hash = Sha256::new();
        let mut buffer = [0; 64 * 1024];
        let mut total = 0;
        while let Ok(n) = reader.read(&mut buffer) {
            if n == 0 {
                return total == self.size && hash.finalize()[..] == self.hash;
            }
            total += n as u64;
            if total > self.size {
                return false;
            }
            hash.update(&buffer[..n]);
        }
        false
    }
}
