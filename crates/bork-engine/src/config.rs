use crate::network::tracker;
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkConfig {
    #[serde(deserialize_with = "listen_address")]
    pub udp_listen: SocketAddr,
    pub stun_servers: Vec<String>,
    pub tracker_urls: Vec<String>,
    pub port_mapping: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    network: NetworkConfig,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            udp_listen: "[::]:0".parse().unwrap(),
            stun_servers: vec![
                "stun.cloudflare.com:3478".into(),
                "stun.miwifi.com:3478".into(),
            ],
            tracker_urls: vec!["https://bork-pex.iii.moe/announce".into()],
            port_mapping: true,
        }
    }
}

fn listen_address<'de, D: serde::Deserializer<'de>>(input: D) -> Result<SocketAddr, D::Error> {
    let raw = String::deserialize(input)?;
    raw.trim()
        .replacen("localhost:", "127.0.0.1:", 1)
        .parse()
        .map_err(serde::de::Error::custom)
}

pub fn config_dir() -> io::Result<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::home_dir().map(|p| p.join("Library/Application Support"));
    #[cfg(not(any(windows, target_os = "macos")))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::home_dir().map(|p| p.join(".config")));
    // 不把空路径或相对路径解析到程序启动时的工作目录。
    base.filter(|p| p.is_absolute())
        .map(|p| p.join("bork"))
        .ok_or_else(|| io::Error::other("无法定位用户配置目录"))
}

pub(crate) fn ensure_dir(dir: &Path) -> io::Result<()> {
    let mut create = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        create.mode(0o700);
    }
    create.recursive(true).create(dir)
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigFile {
    Network,
    Preferences,
}

impl ConfigFile {
    pub fn name(self) -> &'static str {
        match self {
            Self::Network => "config.yml",
            Self::Preferences => "preference.yml",
        }
    }

    pub fn reset(self, dir: &Path) -> io::Result<()> {
        match self {
            Self::Network => {
                default_network_file(dir)?
                    .persist(dir.join(self.name()))
                    .map_err(|e| e.error)?;
                Ok(())
            }
            Self::Preferences => crate::profile::Profile::default().save(dir),
        }
    }

    pub(crate) fn parse<T: serde::de::DeserializeOwned>(self, data: &[u8]) -> io::Result<T> {
        yaml_serde::from_slice(data).map_err(|source| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                ConfigParseError { file: self, source },
            )
        })
    }
}

#[derive(Debug, thiserror::Error)]
#[error("无法解析 {}", file.name())]
pub struct ConfigParseError {
    pub file: ConfigFile,
    pub source: yaml_serde::Error,
}

fn default_network_file(dir: &Path) -> io::Result<tempfile::NamedTempFile> {
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    let text = yaml_serde::to_string(&Config::default()).map_err(io::Error::other)?;
    temp.write_all(text.as_bytes())?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

impl NetworkConfig {
    /// 开发验证只在回环接口发现同机实例。
    pub fn loopback() -> Self {
        Self {
            udp_listen: ([127, 0, 0, 1], 0).into(),
            stun_servers: vec![],
            tracker_urls: vec![],
            port_mapping: false,
        }
    }

    pub fn load(dir: &Path) -> io::Result<Self> {
        let path = dir.join(ConfigFile::Network.name());
        if !path.try_exists()? {
            ensure_dir(dir)?;
            if let Err(err) = default_network_file(dir)?.persist_noclobber(&path)
                && err.error.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(err.error);
            }
        }
        if !path.symlink_metadata()?.is_file() {
            return Err(invalid("config.yml 必须是普通文件"));
        }
        let data = std::fs::read_to_string(&path)?;
        if data.trim().is_empty() {
            return Ok(Self::default());
        }
        let config: Config = ConfigFile::Network.parse(data.as_bytes())?;
        config.network.validate()
    }

    pub(crate) fn validate(mut self) -> io::Result<Self> {
        clean_list(&mut self.stun_servers, valid_stun, "STUN 服务器地址无效")?;
        clean_list(
            &mut self.tracker_urls,
            tracker::valid_url,
            "Tracker 地址无效",
        )?;
        Ok(self)
    }
}

fn clean_list(values: &mut Vec<String>, valid: fn(&str) -> bool, error: &str) -> io::Result<()> {
    if values.len() > 8 {
        return Err(invalid("每组最多配置 8 个服务器"));
    }
    let mut unique = vec![];
    for raw in values.drain(..) {
        let value = raw.trim().to_owned();
        if !valid(&value) {
            return Err(invalid(error));
        }
        if !unique.contains(&value) {
            unique.push(value);
        }
    }
    *values = unique;
    Ok(())
}

fn valid_stun(server: &str) -> bool {
    let Some((host, port)) = server.rsplit_once(':') else {
        return false;
    };
    if host.is_empty()
        || host.contains(char::is_whitespace)
        || !port.parse::<u16>().is_ok_and(|p| p > 0)
    {
        return false;
    }
    !host.contains(':') || server.parse::<SocketAddr>().is_ok()
}
