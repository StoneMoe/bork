[English](README.md) · 简体中文 · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md) · [한국어](README.ko.md)

<p align="center">
  <img src="assets/brand/appicon.png" alt="Bork" width="240">
</p>

Bork 是一款轻量、低延迟的点对点游戏语音应用。用邀请链接加入房间，也可在手机上的 Bork 里扫描房间二维码。无需账号，同一局域网内可离线通话。

在[房间聊天和私聊](openspec/specs/room-chat/spec.md)中可以发送文字、图片和文件。新成员能从在线成员同步近期房间消息。私聊仅限本次入房的双方，离房后重新加入会获得新身份。聊天记录只保存在内存中，最后一人离开后无法恢复。

[文件](openspec/specs/file-transfer/spec.md)在接收者确认保存位置后才开始下载。最多三名成员可同时发来同一房间文件的不同分片。离房前，Bork 会按其他成员的请求，自动上传你发送或下载的房间文件，占用本机上行带宽。下载期间，已校验并写入的分片即可上传。为释放资源，Bork 可能停止提供暂时无人下载的文件。私聊文件只在双方之间传输。

Bork 优先传输语音，力求让通话保持低延迟、稳定、清晰，同时减少 CPU、GPU 和内存占用，给游戏留出资源。

## 传输加密与信任边界

**Bork 信任所有持有同一份邀请的人。** [会话协议](openspec/specs/session-protocol/spec.md)的目标是防止没有邀请的第三方窃听、伪造或篡改传输中的内容。接收端还会检查包序号，拒绝重放的加密包。

[邀请链接、邀请码和二维码](openspec/specs/rooms/spec.md)都包含入房凭证 `RoomSeed`。入房认证只能证明对方持有该凭证。昵称可以重复，`PeerID` 只在本次入房期间有效。Bork 不核验真实身份，也不防范持有邀请的人冒充其他成员。

- **控制消息、聊天和文件**　每对成员通过临时 X25519 密钥交换建立独立会话，用 ChaCha20-Poly1305 保护消息、图片和文件分片。桥接成员能看到握手和转发信息，但仅凭邀请和自己的会话密钥，无法解密另外两人的私聊消息或私聊文件。
- **语音和屏幕共享**　语音、共享画面和系统声音使用 XChaCha20-Poly1305 加密，全房间共用从 `RoomSeed` 派生的密钥。任何持有邀请的人都能解密拿到的媒体包，包括只负责转发的成员。群组媒体不提供前向保密。即使邀请后来才泄露，拿到邀请的人也能解密此前截获的同一房间的媒体包。
- **连接信息**　成员可以获知彼此的 IP 地址和端口。局域网发现会公布房间标签。[STUN](https://www.rfc-editor.org/rfc/rfc8489.html#section-2) 服务能看到请求的源地址。[Tracker](openspec/specs/connectivity/spec.md) 能看到源地址、候选地址以及派生的房间和成员标识。Bork 不向这些服务发送邀请或通信内容。

**只把邀请发给可信的人。** 传输加密无法阻止接收者录制通话或保存内容。本机的 `preference.yml` 以明文保存最近房间的完整邀请，请勿分享该文件。离房或删除本机记录不会使邀请失效。Bork 不支持单独撤销某人的访问权限。邀请泄露后，请新建房间并私下分发新邀请。

## 四人通话实测

**语音处理**　从采集到播放就绪，中位耗时约 **52 ms**，95% 的匹配片段不超过 **57 ms**。在同一台 Windows 电脑上用四路合成语音测了 3 轮，每轮 30 秒。计入默认降噪、回声消除、编解码和缓冲，不含网络和设备延迟。

**弱网通话**　下表模拟四人同时讲话，关闭降噪和回声消除。从采集完成到对方混音，至少 95% 的有效语音帧用时**不到 0.1 秒**，含模拟网络延迟，不含设备延迟。

| 测试场景 | 实测结果 |
| --- | --- |
| **随机丢包 20%**，每人上下行各 6 Mbps，单向延迟 35 ms（3 轮，每轮 10 分钟） | 纠错后，每路语音平均每 1,000 帧丢失**不到 3 帧**。 |
| **边聊边传文件**，上行在 1.5–6 Mbps 之间波动（9 轮） | 3 位队友同时下载同一个 2 MiB 文件，分担了 **55%** 的文件上传流量。原发送者上传了 **3.1 MiB**（均为中位数）。 |

## 架构

- [bork-core](crates/bork-core/) 处理邀请、房间状态和[会话协议](openspec/specs/session-protocol/spec.md)。宿主提供时钟和 I/O。
- [bork-engine](crates/bork-engine/) 管理网络、设备和文件。[bork-media](crates/bork-media/) 负责 Opus 编解码、音频处理和混音。
- [桌面端](crates/bork-desktop/) 在 Windows、macOS 和 Linux 上使用 egui 和 wgpu。
- [Android 和 iOS](mobile/) 通过 Kotlin Multiplatform 共享应用模型，通过 [UniFFI](crates/bork-ffi/) 调用同一套 Rust 引擎。Android 界面使用 Compose 和 Material 3，iOS 使用 SwiftUI 和 UIKit。
- 可选的 [Tracker](tracker/) 帮助成员相互发现，不转发音视频。

## 开发

桌面构建需要稳定版 Rust（Edition 2024）、CMake、C/C++ 工具链和目标平台 SDK。[CI](.github/workflows/build-release.yml) 使用 Rust 1.98.1。

```sh
cargo run --locked -p bork-desktop
cargo test --locked --workspace
cargo build --locked --release -p bork-desktop
```

[移动端构建](AGENTS.md#移动端)使用 `make android` 和 `make ios`。

[开发指南](AGENTS.md#开发) · [现行规格](openspec/specs/) · [发布流程](scripts/release/README.md)
