## Why

等待成员、等待确认和等待画面时，客户端仍会反复唤醒线程或重绘窗口。用户切回应用也可能触发一次与当前操作无关的更新检查。

## What Changes

- 支持检查更新的客户端只在启动时自动检查一次，保留手动检查。
- 等待成员时显示静态提示。减少重复状态通知、同机公告以及没有接收方时的语音编码。
- 按实际发送机会和重传时间调度可靠消息。Windows 共享等待采集或编码进展。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `client-delivery` 桌面等待提示按状态变化刷新。
- `screen-sharing` 共享静止窗口时也能响应观看者的关键帧请求。
- `client-updates` 启动和手动检查的时机在进行中的 signed-client-updates 规格内同步修改。

## Impact

涉及桌面和移动宿主、更新组件、房间核心、音频、网络与 Windows 采集。沿用现有协议和配置。
