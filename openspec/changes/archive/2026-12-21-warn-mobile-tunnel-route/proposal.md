## Why

移动端的 VPN 也可能改变公网探测路径，导致打洞失败或通话绕路。Android 和 iOS 用户需要在房间内主动查看风险，并能忽略本次提示。

## What Changes

房间顶栏显示告警图标。点击后打开原生弹窗，关闭弹窗保留图标，忽略后等待路径恢复。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `client-delivery` 增加移动端的公网探测隧道提示。

## Impact

复用引擎现有探测结果，经 FFI 和共享模型传给 Compose 和 SwiftUI。无需修改协议和权限。
