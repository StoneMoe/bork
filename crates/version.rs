//! 桌面版本资源、命令行和会话声明使用同一个构建版本。
use std::{env, process::Command};

pub fn configure() -> String {
    println!("cargo:rerun-if-env-changed=BORK_VERSION");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        println!("cargo:rerun-if-changed=../../.git/{branch}");
    }
    let version = env::var("BORK_VERSION")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| git(&["describe", "--tags", "--always"]))
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").into());
    println!("cargo:rustc-env=BORK_VERSION={version}");
    version
}

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
