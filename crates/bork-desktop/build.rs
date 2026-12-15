use std::{env, process::Command};

fn main() {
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
    #[cfg(windows)]
    {
        use winresource::{VersionInfo, WindowsResource};

        let icon = "../../assets/brand/appicon.ico";
        println!("cargo:rerun-if-changed={icon}");
        let mut resource = WindowsResource::new();
        // 资源管理器还会读取四段数字版本。开发版的 Git 描述只写入文本字段。
        let parts: Vec<_> = version.split('.').map(str::parse::<u16>).collect();
        if let [Ok(year), Ok(day), Ok(serial)] = parts.as_slice() {
            let number =
                (u64::from(*year) << 48) | (u64::from(*day) << 32) | (u64::from(*serial) << 16);
            resource
                .set_version_info(VersionInfo::FILEVERSION, number)
                .set_version_info(VersionInfo::PRODUCTVERSION, number);
        }
        resource
            .set_icon(icon)
            .set("ProductName", "Bork")
            .set("FileDescription", "Bork")
            .set("OriginalFilename", "bork.exe")
            .set("ProductVersion", &version)
            .set("FileVersion", &version)
            .compile()
            .expect("无法嵌入 Bork 应用资源");
    }
}

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
