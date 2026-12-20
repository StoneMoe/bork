# 用 Rust 重写 Bork 客户端（RIIR）

## Why

Go 版桌面界面持有部分设置和房间历史，还承担 H.264 解码。要在桌面与移动端共用通话引擎、降低后台资源占用并简化构建，需要把这些职责从 WebView 中移出。

## What Changes

- 在同一仓库内逐步替换客户端。Windows、macOS、Linux 共用一套桌面界面。Android 和 iOS 共享应用模型，使用各自平台的原生界面。
- 房间、媒体、网络、文件和持久偏好独立于窗口。换界面时保留引擎及非图形平台模块。
- 桌面运行环境和 Windows 单文件交付已纳入[现行交付规格](../../specs/client-delivery/spec.md)。
- 保留邀请 v1、无固定中心依赖、语音优先和原有信任边界。重写沿用 v3，后续线协议可以随客户端更新演进，无需保证旧客户端互通。

## Capabilities

### New Capabilities

- `client-integration` — 前端能够独立挂接、恢复当前状态、发出命令及展示实时媒体，模块可以独立构建和替换。

### Modified Capabilities

- `connectivity` — 在 Apple 平台使用系统 Bonjour。在 iOS 上使用系统允许的局域网发现和网关协议。
- `client-delivery` — 新增移动端共享模型、操作语义和平台原生交互要求。
- `screen-sharing` — Windows 用户可以通过本机缩略图选择显示器或窗口，确认后开始共享。

## Impact

范围包括客户端、原生平台适配、语言绑定、构建和打包。切换后通过 Git 基线 `eb81144` 或旧版发布物回退。现有邀请可在新客户端使用。外部 Tracker 无需同步部署。此变更不扩展成员权限、不增加常驻服务器，也不承诺新增非 Windows 屏幕发送能力。
