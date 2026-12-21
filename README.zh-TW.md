[English](README.md) · [简体中文](README.zh-CN.md) · 繁體中文 · [日本語](README.ja.md) · [한국어](README.ko.md)

<p align="center">
  <img src="assets/brand/appicon.png" alt="Bork" width="240">
</p>

Bork 是一款輕量、低延遲的點對點遊戲語音應用程式。透過邀請連結加入房間，也可在手機上的 Bork 掃描房間 QR Code。無須註冊帳號，在同一個區域網路內可離線通話。

Bork 優先傳輸語音，力求讓通話維持低延遲、穩定、清晰，同時減少 CPU、GPU 和記憶體用量，為遊戲保留資源。

## 架構

- [bork-core](crates/bork-core/) 處理邀請、房間狀態和[連線協定](openspec/specs/session-protocol/spec.md)。主程式提供時鐘和 I/O。
- [bork-engine](crates/bork-engine/) 管理網路、裝置和檔案。[bork-media](crates/bork-media/) 負責 Opus 編解碼、音訊處理和混音。
- [桌面版](crates/bork-desktop/) 在 Windows、macOS 和 Linux 上使用 egui 和 wgpu。
- [Android 和 iOS](mobile/) 透過 Kotlin Multiplatform 共用應用程式模型，並透過 [UniFFI](crates/bork-ffi/) 呼叫同一套 Rust 引擎。Android 介面採用 Compose 和 Material 3，iOS 採用 SwiftUI 和 UIKit。
- 可選用的 [Tracker](tracker/) 協助成員找到彼此，不轉送音訊或視訊。

## 開發

建置桌面版需要穩定版 Rust（Edition 2024）、CMake、C/C++ 工具鏈和目標平台 SDK。[CI](.github/workflows/build-release.yml) 使用 Rust 1.98.1。

```sh
cargo run --locked -p bork-desktop
cargo test --locked --workspace
cargo build --locked --release -p bork-desktop
```

[行動版建置](AGENTS.md#移动端)使用 `make android` 和 `make ios`。

[開發指南](AGENTS.md#开发) · [現行規格](openspec/specs/) · [發行流程](scripts/release/README.md)
