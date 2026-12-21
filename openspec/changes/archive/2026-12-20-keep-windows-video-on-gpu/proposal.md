## Why

Windows 硬件解码后的 NV12 画面目前要读回内存，再上传到 GPU。1080p30 全帧播放时每秒双向搬运约 178 MiB，读回还可能让解码线程等待 GPU。

## What Changes

- 在兼容的 Windows 设备上让解码器和渲染器共用 GPU 资源，消除逐帧读回和上传。
- 保留其他图形后端和无法使用共享纹理时的播放能力。
- 比较同一视频从解码输入到渲染完成的延迟、CPU、GPU 和内存用量。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `screen-sharing` 增加 Windows 预览和观看时的显存内处理要求。

## Impact

涉及桌面端 Media Foundation 解码、wgpu 纹理和画面交接。采集、发送、媒体协议和语音调度保持不变。
