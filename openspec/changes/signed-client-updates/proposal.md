## Why

现在发布 Bork 需要在多台机器手动构建。直装用户也无法在客户端判断新版本是否来自项目发布者。

## What Changes

- 仓库所有者从默认分支手动触发一次工作流，自动按日期和当日序号生成版本，随后原生构建、签名和发布。
- 桌面和 Android 直装版提示更新。用户决定下载和安装的时机。移动商店渠道使用平台更新机制。
- GitHub Releases 另附未签名的 iOS 真机 IPA，供自行签名和侧载的用户下载。
- 将签名密钥和构建环境分开，让客户端在安装前独立校验下载内容。

## Capabilities

### New Capabilities

- `client-updates`：发布渠道、版本检查、签名校验和安装交接。

### Modified Capabilities

无。沿用客户端交付规格的 Windows 单文件 EXE，保留已有的邀请、房间和语言行为。

## Impact

桌面、移动宿主、共享更新库和 GitHub Actions。直装发布前需要配置长期密钥。普通开发和本地测试不需要发布凭据。
