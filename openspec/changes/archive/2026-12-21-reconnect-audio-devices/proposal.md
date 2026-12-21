## Why

指定麦克风断开后，用户需要手动重试或打开语音设置。设置页通过重新枚举判断设备状态，无法提示设备仍在列表中但启动失败的情况。

## What Changes

- 桌面输入和输出独立自动重连，麦克风恢复后保持静音。
- 桌面语音设置区分设备缺失和启动失败，给出恢复提示。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `group-voice` 补充桌面设备自动重连和故障提示。

## Impact

涉及设备回调、音频线程和桌面界面。沿用现有偏好和房间协议。
