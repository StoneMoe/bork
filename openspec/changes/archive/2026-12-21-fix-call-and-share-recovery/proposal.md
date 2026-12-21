## Why

通话中重名设备可能接管声音。窗口静止或客户端隐藏时，观看者可能无法恢复最新画面。部分诊断信息和忽略记录也会失真。

## What Changes

修复设备重连、观看订阅、静止窗口更新与关键帧恢复。同步播放状态，按本次入房保留隧道提示的忽略记录。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- group-voice：重连时识别同名设备。
- screen-sharing：恢复订阅与静止画面。
- diagnostics：独立显示和记录采集、播放状态。
- client-delivery：切换语言后保留隧道提示的忽略记录。

## Impact

涉及核心、引擎、Windows 采集、桌面和移动端。房间协议与持久化设置不变。
