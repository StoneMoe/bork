## Why

Windows 用户只需下载一个可执行文件。统一分发渠道后，所有 Windows 正式版都可以使用同一套签名更新流程。

## What Changes

- Windows 仅发布 x64 单文件 `bork.exe`，移除商店打包入口及专用资源。
- 发布前检查可执行文件的目标架构和运行依赖。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `client-delivery` — Windows 构建和发布仅交付单文件 EXE。

## Impact

影响 Windows 本地打包、GitHub Actions 和发布说明。其他平台及已安装的旧版不变。
