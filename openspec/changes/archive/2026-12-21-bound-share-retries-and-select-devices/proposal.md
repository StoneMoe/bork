## Why

静止画面的分片过期后，队列会排空。此时直接补发同样大小的关键帧会反复超时，挤占语音带宽。同名设备重新编号后，单靠名称也无法识别用户主动选择的新设备。

## What Changes

补帧前处理拥塞。设备菜单和重连共用原生设备标识。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- group-voice：允许主动选择同名设备。
- screen-sharing：限制静止画面的连续补发。

## Impact

桌面音频选择与 Windows 共享。保持偏好文件格式和房间协议。
