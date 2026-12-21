use super::manifest::{Channel, Release, stable};
use reqwest::{
    StatusCode,
    blocking::{Client, Response},
    redirect::Policy,
};
use semver::Version;
use serde::Deserialize;
use std::{
    collections::VecDeque,
    fs::File,
    io::{Read, Seek, Write},
    path::Path,
    time::{Duration, Instant},
};

const RELEASES: &str = "https://github.com/StoneMoe/bork/releases";
const MAX_MANIFEST: usize = 32 * 1024;

#[derive(Deserialize)]
struct Mirror<'a> {
    origin: &'a str,
}

// 与主页共用构建时固定的列表。网络响应不能指定新的下载主机。
fn mirrors() -> Vec<Mirror<'static>> {
    serde_json::from_str(include_str!("../../../scripts/release/mirrors.json")).unwrap()
}

fn fetch(url: &str) -> Result<Response, ()> {
    let policy = Policy::custom(|attempt| {
        let host = attempt.url().host_str().unwrap_or_default();
        if attempt.previous().len() < 5
            && attempt.previous().first().and_then(|u| u.host_str()) == Some("github.com")
            && (host == "github.com" || host.ends_with(".githubusercontent.com"))
        {
            attempt.follow()
        } else {
            attempt.error("invalid update redirect")
        }
    });
    let response = Client::builder()
        .https_only(true)
        .redirect(policy)
        .referer(false)
        .timeout(Duration::from_secs(10))
        .build()
        .and_then(|client| client.get(url).send())
        .map_err(|_| ())?;
    (response.status() == StatusCode::OK)
        .then_some(response)
        .ok_or(())
}

fn read_manifest(channel: &Channel, url: &str) -> Result<Option<Release>, ()> {
    let mut response = fetch(url)?;
    let start = Instant::now();
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let n = response.read(&mut buffer).map_err(|_| ())?;
        if n == 0 {
            break;
        }
        // 单次读取的超时无法限制持续发送少量字节的响应。
        if bytes.len() + n > MAX_MANIFEST || start.elapsed() >= Duration::from_secs(10) {
            return Err(());
        }
        bytes.extend_from_slice(&buffer[..n]);
    }
    channel.verify(&bytes)
}

pub fn check(channel: &Channel, previous: Option<Version>) -> Result<Option<Release>, ()> {
    select_release(previous, |url| read_manifest(channel, url))
}

pub(super) fn select_release(
    previous: Option<Version>,
    read: impl Fn(&str) -> Result<Option<Release>, ()>,
) -> Result<Option<Release>, ()> {
    // 已经提示过的新版是本次运行的下限，过期的签名清单不能撤回提示。
    let version = |release: &Option<Release>| release.as_ref().and_then(|r| stable(&r.version));
    let github = format!("{RELEASES}/latest/download/bork-update.json");
    if let Ok(release) = read(&github)
        && version(&release) >= previous
    {
        return Ok(release);
    }
    tracing::info!("主站未返回可用的更新清单，检查备用站点");
    mirrors()
        .into_iter()
        .filter_map(|m| read(&format!("{}/bork-update.json", m.origin)).ok())
        .filter(|release| version(release) >= previous)
        .max_by_key(version)
        .ok_or(())
}

pub fn download(
    channel: &Channel,
    release: &Release,
    dir: &Path,
    progress: impl Fn(u64),
) -> Result<File, ()> {
    let path = format!("v{}/{}", release.version, channel.target.filename());
    let mut urls = vec![format!("{RELEASES}/download/{path}")];
    urls.extend(mirrors().iter().map(|m| format!("{}/{path}", m.origin)));
    download_from(&urls, release, dir, progress, fetch, slow_start)
}

pub(super) fn download_from<R: Read>(
    urls: &[String],
    release: &Release,
    dir: &Path,
    progress: impl Fn(u64),
    mut get: impl FnMut(&str) -> Result<R, ()>,
    slow_start: impl Fn(Duration, u64, u64) -> bool,
) -> Result<File, ()> {
    // 首轮跳过的慢源可能仍能下载。按原顺序补试，每个慢源最多补试一次。
    let mut slow = VecDeque::new();
    let mut remaining = urls.iter();
    while let Some(url) = remaining.next().or_else(|| slow.pop_front()) {
        let Ok(response) = get(url) else {
            tracing::warn!("请求更新包失败");
            continue;
        };
        // 不拼接不同来源的内容。临时文件随句柄关闭删除，磁盘错误无需换源。
        let file = tempfile::tempfile_in(dir).map_err(|_| ())?;
        let skip =
            |elapsed, received| remaining.len() > 0 && slow_start(elapsed, received, release.size);
        match receive(response, file, release, skip, &progress)? {
            Transfer::Verified(file) => return Ok(file),
            Transfer::Slow => {
                tracing::info!("更新下载过慢，稍后重试这个来源");
                slow.push_back(url);
            }
            Transfer::Failed => tracing::warn!("更新下载中断或校验失败"),
        }
        progress(0);
    }
    Err(())
}

enum Transfer {
    Verified(File),
    Slow,
    Failed,
}

fn receive(
    mut response: impl Read,
    mut file: File,
    release: &Release,
    skip: impl Fn(Duration, u64) -> bool,
    progress: &impl Fn(u64),
) -> Result<Transfer, ()> {
    let start = Instant::now();
    let mut last = start;
    let mut received = 0;
    let mut buffer = [0; 64 * 1024];
    while let Ok(n) = response.read(&mut buffer) {
        if n == 0 {
            return Ok(match verify_file(release, file) {
                Ok(file) => Transfer::Verified(file),
                Err(()) => Transfer::Failed,
            });
        }
        received += n as u64;
        if received > release.size {
            return Ok(Transfer::Failed);
        }
        if skip(start.elapsed(), received) {
            return Ok(Transfer::Slow);
        }
        file.write_all(&buffer[..n]).map_err(|_| ())?;
        if last.elapsed() >= Duration::from_millis(120) {
            progress(received);
            last = Instant::now();
        }
    }
    Ok(Transfer::Failed)
}

// 只在起步阶段放弃慢速来源，避免大文件接近完成时从头下载。
fn slow_start(elapsed: Duration, received: u64, size: u64) -> bool {
    elapsed >= Duration::from_secs(10) && received < (1024 * 1024).min(size / 4)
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
