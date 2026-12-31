## Why

房间只有自己时，侧栏连接提示需要悬停才能看到排查建议。窄侧栏空间有限，用户需要直接读到当前连接状态，遇到长时间等待时也能看到有用的建议。

## What Changes

- 连接提示直接显示无标点短句，取消悬停和键盘焦点。
- 单行能容纳的信息一起显示，放不下时再轮换。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `client-delivery` 调整桌面等待成员时的提示和重绘行为。

## Impact

只改桌面房间仅有本机成员时的连接提示，保留成员资料和版本说明交互。
