use super::manifest::{Channel, Release};
use reqwest::{
    blocking::{Client, Response},
    redirect::Policy,
};
use std::fs::File;
use std::{
    io::{Read, Seek, Write},
    path::Path,
    time::{Duration, Instant},
};

const RELEASES: &str = "https://github.com/StoneMoe/bork/releases";
const MAX_MANIFEST: u64 = 32 * 1024;

fn fetch(path: &str, timeout: u64) -> Result<Response, ()> {
    let policy = Policy::custom(|attempt| {
        let host = attempt.url().host_str().unwrap_or_default();
        if attempt.previous().len() < 5
            && (host == "github.com" || host.ends_with(".githubusercontent.com"))
        {
            attempt.follow()
        } else {
            attempt.error("invalid update redirect")
        }
    });
    Client::builder()
        .https_only(true)
        .redirect(policy)
        .referer(false)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout))
        .build()
        .and_then(|client| client.get(format!("{RELEASES}/{path}")).send())
        .and_then(Response::error_for_status)
        .map_err(|_| ())
}

pub fn check(channel: &Channel) -> Result<Option<Release>, ()> {
    let mut bytes = Vec::new();
    fetch("latest/download/bork-update.json", 25)?
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err(());
    }
    channel.verify(&bytes)
}

pub fn download(
    channel: &Channel,
    release: &Release,
    dir: &Path,
    progress: impl Fn(u64),
) -> Result<File, ()> {
    let path = format!(
        "download/v{}/{}",
        release.version,
        channel.target.filename()
    );
    let mut response = fetch(&path, 600)?;
    // Unix 立即解除路径，Windows 拒绝共享并在关闭时删除。退出时不会留下半个安装包。
    let mut file = tempfile::tempfile_in(dir).map_err(|_| ())?;
    let mut last = Instant::now();
    let mut received = 0;
    let mut buffer = [0; 64 * 1024];
    loop {
        let n = response.read(&mut buffer).map_err(|_| ())?;
        if n == 0 {
            break;
        }
        received += n as u64;
        if received > release.size {
            return Err(());
        }
        file.write_all(&buffer[..n]).map_err(|_| ())?;
        if last.elapsed() >= Duration::from_millis(120) {
            progress(received);
            last = Instant::now();
        }
    }
    verify_file(release, file)
}

// 只交接下载时打开的文件。用户可能在下载完成后隔很久才选择安装。
pub fn verify_file(release: &Release, mut file: File) -> Result<File, ()> {
    file.rewind().map_err(|_| ())?;
    if !release.matches(&mut file) {
        return Err(());
    }
    file.rewind().map_err(|_| ())?;
    Ok(file)
}
