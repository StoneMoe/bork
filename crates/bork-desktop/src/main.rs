#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod app;
mod icons;
mod lobby;
mod room;
mod settings;
mod startup;
mod style;
mod update;
mod video;
mod window;

use bork_engine::{Engine, config_dir, init_logging};
use eframe::egui;
use std::{
    io::{self, Write},
    process::ExitCode,
};

const VERSION: &str = env!("BORK_VERSION");

fn main() -> ExitCode {
    if let Some(arg) = std::env::args_os().nth(1) {
        #[cfg(windows)]
        {
            // Windows 的 GUI 程序默认没有终端。仅带参数启动时尝试复用父进程的控制台。
            use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
            unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        }
        match arg.to_str() {
            Some("--version") => {
                let _ = writeln!(io::stdout(), "bork {VERSION}");
                return ExitCode::SUCCESS;
            }
            Some("--help" | "-h") => {
                let _ = writeln!(io::stdout(), "bork [--version]");
                return ExitCode::SUCCESS;
            }
            _ => {
                let _ = writeln!(io::stderr(), "bork [--version]");
                return ExitCode::from(2);
            }
        }
    }
    match launch() {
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

fn open_engine() -> Result<Engine, bork_engine::Error> {
    #[cfg(feature = "screenshots")]
    if std::env::var_os("BORK_PREVIEW").is_some() {
        return Engine::new(bork_engine::NetworkConfig::loopback());
    }
    Engine::open(&config_dir()?)
}

fn launch() -> Result<(), Box<dyn std::error::Error>> {
    init_logging();
    let engine = open_engine();
    // Windows 在创建窗口时直接使用 EXE 中的图标。空图标让 eframe 跳过默认图标。
    #[cfg(windows)]
    let icon = egui::IconData::default();
    #[cfg(not(windows))]
    let icon =
        eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/brand/appicon.png"))?;
    let viewport = egui::ViewportBuilder::default()
        .with_title("Bork")
        .with_icon(icon)
        .with_decorations(!cfg!(windows) || engine.is_err())
        .with_inner_size([900.0, 620.0])
        .with_min_inner_size([800.0, 600.0]);
    // 保留系统窗口按钮，让大厅和房间顶栏占用原生标题栏的空间。
    #[cfg(target_os = "macos")]
    let viewport = viewport
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false);
    let mut options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };
    // 保留 eframe 的低延迟显示设置，减少输入反馈在显示队列中等待的时间。
    configure_graphics(&mut options.wgpu_options);
    window::run(options, move |cc| match engine {
        Ok(engine) => Box::new(app::App::new(cc, engine)),
        Err(error) => {
            style::install(&cc.egui_ctx);
            Box::new(startup::Recovery::Failed(error))
        }
    })?;
    Ok(())
}

fn configure_graphics(config: &mut eframe::WgpuConfiguration) {
    use eframe::{egui_wgpu, wgpu};
    use std::sync::Arc;
    let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut config.wgpu_setup else {
        return;
    };
    setup.power_preference =
        wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::LowPower);
    let create = setup.device_descriptor.clone();
    setup.device_descriptor = Arc::new(move |adapter| {
        let mut device = create(adapter);
        device.memory_hints = wgpu::MemoryHints::MemoryUsage;
        if adapter.get_info().backend == wgpu::Backend::Dx12 {
            // DX12 按上限预分配描述符堆。字体、缩略图和视频只用到默认百万个槽位中的一小部分。
            device.required_limits.max_non_sampler_bindings = 8192;
            device.required_features |= adapter.features() & wgpu::Features::TEXTURE_FORMAT_NV12;
        }
        device
    });
    #[cfg(windows)]
    if wgpu::Backends::from_env().is_none() {
        // 只初始化一个图形后端，避免同时保留 GL 和 DX12 的驱动资源。
        setup.instance_descriptor.backends = wgpu::Backends::DX12;
    }
}
