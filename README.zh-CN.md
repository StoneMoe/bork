[English](README.md) · 简体中文 · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md) · [한국어](README.ko.md)

<p align="center">
  <img src="assets/brand/appicon.png" alt="Bork" width="240">
</p>

Bork 是一款轻量、低延迟的点对点游戏语音应用。用邀请链接加入房间，也可在手机上的 Bork 里扫描房间二维码。无需账号，同一局域网内可离线通话。

Bork 优先传输语音，力求让通话保持低延迟、稳定、清晰，同时减少 CPU、GPU 和内存占用，给游戏留出资源。

## 架构

- [bork-core](crates/bork-core/) 处理邀请、房间状态和[会话协议](openspec/specs/session-protocol/spec.md)。宿主提供时钟和 I/O。
- [bork-engine](crates/bork-engine/) 管理网络、设备和文件。[bork-media](crates/bork-media/) 负责 Opus 编解码、音频处理和混音。
- [桌面端](crates/bork-desktop/) 在 Windows、macOS 和 Linux 上使用 egui 和 wgpu。
- [Android 和 iOS](mobile/) 通过 Kotlin Multiplatform 共享应用模型，通过 [UniFFI](crates/bork-ffi/) 调用同一套 Rust 引擎。Android 界面使用 Compose 和 Material 3，iOS 使用 SwiftUI 和 UIKit。
- 可选的 [Tracker](tracker/) 帮助成员相互发现，不转发音视频。

## 开发

桌面构建需要稳定版 Rust（Edition 2024）、CMake、C/C++ 工具链和目标平台 SDK。[CI](.github/workflows/build-release.yml) 使用 Rust 1.98.1。

```sh
cargo run --locked -p bork-desktop
cargo test --locked --workspace
cargo build --locked --release -p bork-desktop
```

[移动端构建](AGENTS.md#移动端)使用 `make android` 和 `make ios`。

[开发指南](AGENTS.md#开发) · [现行规格](openspec/specs/) · [发布流程](scripts/release/README.md)
