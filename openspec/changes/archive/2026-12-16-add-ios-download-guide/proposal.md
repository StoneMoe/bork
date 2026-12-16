## Why

下载页缺少 iOS 入口。用户在 iPhone 或 iPad 上点开未签名的 IPA 无法直接安装，需要在下载前了解如何签名、安装和续签。

## What Changes

- 在所有平台列表中加入 iOS。iPhone 和 iPad 的主按钮先打开安装指南。
- 说明签名、安装和续签方式。在指南内提供已核验的 IPA 下载入口。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `client-delivery`：独立下载页支持 iOS 侧载，兼容没有 IPA 的正式版。

## Impact

静态站点、发行附件名和发布说明。保留现有直装渠道和签名机制。
