## Why

同处一室或正在看电脑屏幕时，把邀请从一台设备转发到另一台设备需要额外操作。保留现有复制和系统分享能力，允许手机直接扫描邀请。

## What Changes

- 桌面、Android 和 iOS 在房间内提供邀请二维码和复制链接。移动端保留系统分享。
- Android 和 iOS 在加入房间时可打开相机扫码，确认房间名后加入。粘贴仍然可用。
- 复用现有邀请 v1，二维码只在本机生成和识别。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `rooms` 增加邀请展示方式和扫码加入流程。
- `client-delivery` 增加各平台的邀请操作和移动端扫码权限交互。

## Impact

涉及桌面客户端、移动端、引擎和 UniFFI 绑定。移动客户端增加可选相机权限。邀请格式、历史记录和会话协议不变。
