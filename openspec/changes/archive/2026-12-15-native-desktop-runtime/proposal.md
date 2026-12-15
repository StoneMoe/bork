## Why

现行交付规格仍要求 Windows 版内嵌 WebView2 引导程序。桌面客户端已改用原生界面，开发者按旧规格验收会误判当前发布包。

## What Changes

- 将 Rust 重写中已完成的桌面运行环境要求合入现行规格，覆盖首次启动和独立构建。
- 从重写的交付增量中移出该要求，保留移动端交互要求。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `client-delivery` — 三个桌面平台共用原生界面，启动不需要安装浏览器运行时。

## Impact

仅调整交付规格和开发入口。沿用现有构建流程、Windows 单文件要求和语言设置行为。
