## Context

2K 桌面的突变可能生成接近单帧上限的画面。计入分片和包头后，一张 256 KiB 的画面在 4 Mbps 时约占用 580 ms，足以触发原有的 570 ms 积压判断。此时出口可能刚为保护语音而大幅降速。按瞬时速率选档会从 1440p 跳到 180p。逐档恢复至少需 50 秒，单次抖动还会重置稳定期。另一条路径会把连续超限当作永久设备限制。现场缺少日志，不能断定某次分享的触发原因。

## Goals / Non-Goals

优先保护通话，尽可能保留文字细节，控制空闲占用和解码等待。沿用 H.264 Annex-B、原始分享范围、媒体分发与系统声音权限。其他平台本次只扩展观看，不新增采集入口。

## Decisions

- 出口继续立即退让。编码端先减帧，反复接近发送时限才降低空间分辨率。送不完最低档时加快退让。若本机分片过期，等队列回落后请求新关键帧，避免直接在已有积压上叠加大帧。短时抖动扣除观察时间，无人观看、暂停和停帧不能累积升档时间。升档后很快失败时延长重试间隔。只把无法启用的设备档位作为能力上限。
- Windows 优先使用原生窗口采集和同显卡的硬编。采集与编码分别判断可用性。软编控制帧率和分辨率，继续依赖系统媒体组件。显示器的备用采集只能用于支持的已选择显示器，不绕过权限、不代替窗口。
- Windows 播放保留显存内显示、常规 D3D11、系统软解。macOS 使用 VideoToolbox，Linux 按需使用本机 GStreamer 硬解，两者都保留内置 OpenH264。Android 使用 MediaCodec，iOS 使用系统播放器，按可用能力恢复。解码切换从完整关键帧开始。
- 日志只在关键状态变化时记录。沿用内存容量和导出入口，移动宿主只上报固定事件、尺寸。诊断不接收自由格式的宿主错误。

## 支持范围

| 平台 | 首选路径 | 回退与限制 |
| --- | --- | --- |
| Windows x64 发送 | WGC 采集，当前 D3D11 设备上的 H.264 编码器 | 缺少 WGC 接口时仅对所选未旋转显示器尝试 DXGI。尝试较低分辨率硬编，再用系统软编。无硬件 D3D11 设备时尝试 WARP。依赖 Windows 系统媒体组件。 |
| Windows x64 观看 | DX12 同设备显示 | 常规 D3D11 解码和像素上传，再到系统软解。 |
| macOS ARM64 观看 | [VideoToolbox 硬解](https://developer.apple.com/documentation/videotoolbox/kvtvideodecoderspecification_requirehardwareacceleratedvideodecoder) | OpenH264 软解。按有效区域上传 NV12。 |
| Linux x86_64 观看 | 已安装的 GStreamer 1.x 和 [VA](https://gstreamer.freedesktop.org/documentation/va/vah264dec.html) 或 [NVIDIA](https://gstreamer.freedesktop.org/documentation/nvcodec/nvh264dec.html) 插件 | 缺少库、插件或无法及时交付对应帧时使用内置 OpenH264。启动和通话无需 GStreamer。 |
| Android 观看 | MediaCodec 输出到 Surface，API 29 起按[硬件能力](https://developer.android.com/reference/android/media/MediaCodecInfo#isHardwareAccelerated())排序 | 旧系统使用系统排序。按可用列表尝试后续解码器，包括系统提供的软解。 |
| iOS 观看 | 系统播放器 | [资源中断时清空队列](https://developer.apple.com/documentation/avfoundation/avsamplebufferdisplaylayer/requiresflushtoresumedecoding)，等待关键帧。iOS 17 起还可通过 [VideoToolbox](https://developer.apple.com/documentation/videotoolbox/kvtvideodecoderspecification_enablehardwareacceleratedvideodecoder) 尝试系统软解。 |

## Risks / Trade-offs

- 试升需要新关键帧，会有短暂停顿。观察积压和试升结果，避免反复重建编码器。
- 旧设备可能既无法安全采集，也缺少软件编解码组件。明确提示相应环节失败，语音继续。

## 验证与边界

同一台 Windows 电脑上用两个引擎和模拟限速的 UDP 回环发送 2560×1440 测试窗口。关闭麦克风与系统声音。对照使用改动前的采集和画质实现。接收端统计完整压缩帧，未计入解码和显示时间。分辨率只表示画面尺寸，不能代替文字可读性测量。

- 每 1.5 秒在白底与噪点背景间切换，持续移动色块。5 Mbps 时做两轮各 18 秒。旧版最低分别为 180p 和 540p，新版两轮最低均为 1080p。完整帧到达间隔 P95 分别从 64、69 ms 上升到 216、162 ms，新版最长间隔约 2 秒。30 Mbps 时两版都保持 1440p，P95 分别为 96、92 ms。
- 噪点背景上移动色块，前 5.5 秒限速 0.25 Mbps，随后恢复到 30 Mbps。旧版在带宽恢复后 0.04 秒收到 180p，26.5 秒后仍只有 540p。新版约 1.09 秒收到首帧 360p，约 12.3 秒后恢复 1440p。每次切档均从关键帧开始。
- 自建窗口验证 Windows 硬编、软件编码和强制 WARP，模拟编码器拒绝 2K 和硬编不可用。DX12 回环验证解码与显示。旧系统的显示器备用采集只验证了拒绝不匹配来源，未验证真实显示器、HDR 和混合显卡。
- Linux 在 WSL 验证缺硬解插件及经测试插件交付 NV12，单独验证 OpenH264。macOS 解码模块通过 ARM64 交叉类型检查。Android 通过编译和 lint。当前环境缺少 Xcode，未编译 iOS。Linux 硬解与 Apple、Android 真机播放待实机验证。
