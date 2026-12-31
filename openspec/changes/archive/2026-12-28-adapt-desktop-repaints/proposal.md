## Why

高刷新率屏幕上的拖动和滚动受 60 FPS 上限限制。用户在主屏切回游戏后，副屏上的共享画面也会降到每秒最多 10 帧。

## What Changes

- 连续交互跟随窗口所在屏幕的刷新节奏。交互结束后恢复常规上限。
- 可见窗口在失焦后观看远端共享时，常规更新仍允许最高 30 FPS。其余失焦场景保留 10 FPS 上限。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `client-delivery` 调整桌面窗口的按需重绘规则。

## Impact

仅涉及桌面窗口调度和共享画面的显示。通话、视频采集和发送节奏保持不变。
