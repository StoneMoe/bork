#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod app;
mod icons;
mod lobby;
mod room;
mod settings;
mod style;
mod update;
mod video;

use bork_engine::{Engine, config_dir, init_logging};
use eframe::egui;
use std::{
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

const VERSION: &str = env!("BORK_VERSION");
const LOGO: &[u8] = include_bytes!("../../../assets/brand/appicon.png");

fn main() -> ExitCode {
    let args = std::env::args_os().skip(1);
    #[cfg(windows)]
    if args.len() != 0 {
        // Windows 的 GUI 程序默认没有终端。仅带参数启动时尝试复用父进程的控制台。
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
    let mut log = false;
    for arg in args {
        match arg.to_str() {
            Some("--version") => {
                let _ = writeln!(io::stdout(), "bork {VERSION}");
                return ExitCode::SUCCESS;
            }
            Some("--log-file") => log = true,
            Some("--help" | "-h") => {
                let _ = writeln!(io::stdout(), "bork [--log-file] [--version]");
                return ExitCode::SUCCESS;
            }
            _ => {
                let _ = writeln!(io::stderr(), "bork [--log-file] [--version]");
                return ExitCode::from(2);
            }
        }
    }
    match launch(log) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Bork 启动失败 {e}");
            let _ = rfd::MessageDialog::new()
                .set_title("Bork")
                .set_description(format!("无法启动 Bork\n{e}"))
                .set_level(rfd::MessageLevel::Error)
                .show();
            ExitCode::FAILURE
        }
    }
}

struct Host {
    engine: Engine,
    logs: Option<PathBuf>,
    warning: Option<String>,
}

fn open(log: bool) -> Result<Host, Box<dyn std::error::Error>> {
    #[cfg(feature = "screenshots")]
    if std::env::var_os("BORK_PREVIEW").is_some() {
        return Ok(Host {
            engine: Engine::new(bork_engine::NetworkConfig::loopback())?,
            logs: log
                .then(config_dir)
                .transpose()?
                .map(|dir| dir.join("logs")),
            warning: None,
        });
    }
    let base = config_dir()?;
    let (logs, warning) = match init_logging(&base, log) {
        Ok(path) => (path, None),
        Err(_) => (None, Some("无法写入日志。仍可以复制诊断报告。".into())),
    };
    tracing::info!(version = VERSION, "启动 Bork");
    Ok(Host {
        engine: Engine::open(&base)?,
        logs,
        warning,
    })
}

fn launch(log: bool) -> Result<(), Box<dyn std::error::Error>> {
    let host = open(log)?;
    let icon = eframe::icon_data::from_png_bytes(LOGO)?;
    let viewport = egui::ViewportBuilder::default()
        .with_title("Bork")
        .with_icon(icon)
        .with_decorations(!cfg!(windows))
        .with_inner_size([900.0, 620.0])
        .with_min_inner_size([800.0, 600.0]);
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        wgpu_options: graphics(),
        ..Default::default()
    };
    eframe::run_native(
        "Bork",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, host)))),
    )?;
    Ok(())
}

fn graphics() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::{egui_wgpu, wgpu};
    use std::sync::Arc;
    let mut config = egui_wgpu::WgpuConfiguration::default();
    let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut config.wgpu_setup else {
        return config;
    };
    setup.power_preference =
        wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::LowPower);
    let create = setup.device_descriptor.clone();
    setup.device_descriptor = Arc::new(move |adapter| wgpu::DeviceDescriptor {
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        ..create(adapter)
    });
    #[cfg(windows)]
    if wgpu::Backends::from_env().is_none() {
        // 只初始化一个图形后端，避免同时保留 GL 和 DX12 的驱动资源。
        setup.instance_descriptor.backends = wgpu::Backends::DX12;
    }
    config
}
