## Why

桌面端发送短消息后，部分显示缩放比例下的气泡会在相邻像素间跳动。只有一两条短消息时也会出现滚动条，影响阅读并触发持续重绘。

## What Changes

- 让短对话靠近输入框，只有内容溢出时才允许滚动。
- 保留长对话的自动贴底、上翻阅读和返回最新消息。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `room-chat` 明确桌面聊天贴底和滚动条的显示条件。

## Impact

仅影响桌面房间聊天和私聊的消息列表。
