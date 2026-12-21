## Why

Bork 已定期检查网卡变化，Windows、Linux 和 Android 的 mDNS 服务还会独立枚举网卡。关闭重复检查可以减少房间内的后台工作，同时需要保留指定监听地址恢复后的局域网发现能力。

## What Changes

由 Bork 统一检测监听地址变化并重建 mDNS 服务。保留系统 Bonjour 的行为。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `connectivity` 统一局域网发现的网卡变化检查。

## Impact

影响非 Apple 平台的网卡检查和 mDNS 服务初始化。协议和配置不变。
