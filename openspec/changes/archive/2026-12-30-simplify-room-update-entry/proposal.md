## Why

同一房间可能有多名成员的协议都比本机新。在每一行重复检查更新，容易让人误以为每条连接都要单独处理。成员行需要说清无法连接的原因。

## What Changes

- 成员行只显示本机或对方版本过低，去掉操作和升级建议。
- 复用顶部的更新入口，按当前渠道和已有更新进度响应。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `client-delivery` 统一房间内的版本原因和更新入口。

## Impact

涉及桌面、Android 和 iOS 的成员列表及工具栏。会话协议、更新服务和安装流程保持不变。
