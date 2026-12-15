## REMOVED Requirements

### Requirement: 桌面客户端运行环境

**Reason**: 桌面客户端已改用原生界面，旧版安装浏览器运行时的场景不再适用。
**Migration**: 以“桌面原生界面与独立构建”要求验收启动和构建。用户无需安装或移除任何浏览器组件。

## ADDED Requirements

### Requirement: 桌面原生界面与独立构建

Windows、macOS 和 Linux 桌面客户端 SHALL 共用原生界面。启动、入房、通话、设置、屏幕预览和观看共享均不依赖浏览器或 WebView。桌面客户端可独立构建，无需网页前端工具链。

#### Scenario: 首次运行 Windows 版

- **WHEN** 用户在受支持的 Windows 电脑上首次打开 `bork.exe`
- **THEN** 客户端直接显示大厅，无需另行下载或安装界面运行时

#### Scenario: 独立构建桌面客户端

- **WHEN** 开发者已安装目标平台所需的 Rust、原生构建工具、系统 SDK 和媒体依赖
- **THEN** 可以单独构建桌面客户端，无需安装 Go、Wails 或 Node.js，也无需构建移动端、Tracker 或生成网页资源
