## Why

单人房间的连接状态和排查建议可能因为侧栏宽度而轮换，用户需要等候才能读完。侧栏在这个场景有足够的高度，可以同时展示两条信息。

## What Changes

- 第一行保留当前连接状态，第二行用次要色显示补充提示。
- 移除轮换、延迟展示和相应的计时状态。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `client-delivery` 单人房间的连接提示和动画范围。

## Impact

仅影响桌面成员列表。连接流程和成员操作不变。
