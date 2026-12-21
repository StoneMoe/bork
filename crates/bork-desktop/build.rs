#[path = "../version.rs"]
mod version;

fn main() {
    let version = version::configure();
    #[cfg(not(windows))]
    let _ = version;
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
