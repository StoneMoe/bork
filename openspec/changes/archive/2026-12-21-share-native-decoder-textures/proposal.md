## Why

部分 Windows 设备只能用原生 D3D11 硬解 AV1。观看时每帧读回 CPU 再上传，增加内存带宽开销，还会让解码线程等待 GPU。

## What Changes

- 在同一块显卡上为原生 D3D11 硬解和 DX12 渲染共享 NV12 纹理。保留原有单队列路径和像素上传回退。
- 在诊断中区分实际使用的播放路径。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `screen-sharing` 扩展 Windows 显存内播放的设备范围。

## Impact

仅涉及 Windows 桌面解码显示。不改变订阅、协议、编码优先级或其他平台行为。
