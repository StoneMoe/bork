[English](README.md) · [简体中文](README.zh-CN.md) · 繁體中文 · [日本語](README.ja.md) · [한국어](README.ko.md)

<p align="center">
  <img src="assets/brand/appicon.png" alt="Bork" width="240">
</p>

Bork 是一款輕量、低延遲的點對點遊戲語音應用程式。透過邀請連結加入房間，也可在手機上的 Bork 掃描房間 QR Code。無須註冊帳號，在同一個區域網路內可離線通話。

在[房間聊天和私聊](openspec/specs/room-chat/spec.md)中可以傳送文字、圖片和檔案。新成員能從線上成員同步近期的房間訊息。私聊僅限本次加入房間的雙方，離開後重新加入會取得新身分。聊天記錄只保存在記憶體中，最後一人離開後無法還原。

[檔案](openspec/specs/file-transfer/spec.md)在接收者確認儲存位置後才會開始下載。最多三名成員可同時傳送同一房間檔案的不同片段。離開房間前，Bork 會依其他成員的要求，自動上傳你傳送或下載的房間檔案，占用本機上傳頻寬。下載期間，已驗證並寫入的片段即可上傳。為了釋放資源，Bork 可能停止提供暫時無人下載的檔案。私聊檔案只在雙方之間傳輸。

Bork 優先傳輸語音，力求讓通話維持低延遲、穩定、清晰，同時減少 CPU、GPU 和記憶體用量，為遊戲保留資源。

## 四人通話實測

**語音處理**　從擷取到準備好播放，耗時中位數約 **52 ms**，95% 的比對片段不超過 **57 ms**。在同一台 Windows 電腦上用四路合成語音測了 3 輪，每輪 30 秒。計入預設的降噪、回音消除、編解碼和緩衝，不含網路和裝置延遲。

**網路不穩時**　下表模擬四人同時說話，關閉降噪和回音消除。從擷取完成到對方混音，至少 95% 的有效語音訊框耗時**不到 0.1 秒**，含模擬網路延遲，不含裝置延遲。

| 測試情境 | 實測結果 |
| --- | --- |
| **隨機封包遺失率 20%**，每人上傳和下載各 6 Mbps，單向延遲 35 ms（3 輪，每輪 10 分鐘） | 錯誤更正後，每路語音平均每 1,000 個訊框遺失**不到 3 個**。 |
| **邊聊邊傳檔案**，上傳速度在 1.5–6 Mbps 之間波動（9 輪） | 3 位隊友同時下載同一個 2 MiB 檔案，分擔了 **55%** 的檔案上傳流量。原傳送者上傳了 **3.1 MiB**（均為中位數）。 |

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
