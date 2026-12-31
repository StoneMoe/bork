# Bork 开发指南

- 当前行为与约束以 [OpenSpec 现行规格](openspec/specs/) 为准，进行中的[变更](openspec/changes/)描述目标及实施决策。
- 当文档与实现冲突时提醒用户。
- 当事实或用户要求有更新时，同步更新相关文档。

## 产品目标

- 保持低延迟、稳定、清晰的语音通话。
- 语音传输优先。带宽或发送队列紧张时，屏幕共享和文件传输为语音让路。
- 保持低资源占用。减少启动、空闲、通话和屏幕共享时的 CPU、GPU 和内存开销，给游戏留出资源。优化时保留语音质量和交互响应速度。

## 工作原则

### 降低复杂度

- 拒绝在没有明确收益时增加引入更多状态、变量。
- 圈复杂度尽量控制在 7 以下。
- 尽可能保持单一事实来源，避免在多处维护相同信息。

### 保持干净

- 实现功能与需求时，以最小、最简单、清楚、可维护的机制满足真实产品需求。
- 修复问题时，默认采用最小的根因修复。优先删除多余机制，再复用已有状态、所有权和单一事实来源。
- 在任何时候，严格控制技术债务的增长，尽量避免增加状态、重试、缓存、抽象、依赖、通用框架或绕过方案。
- 若需要复杂机制，必须先评估收益。
- 实现应该足够正确、足够简单和易于维护，但不追求理论场景的完美防御。
- 对于状态同步问题，应该评估为了修复而引入的状态、分支、抽象和维护成本是否值得。
- 如果能在可接受的时间内达到最终一致性，并且用户体验并无大碍，则无需追求状态的完全及时同步，实现最终一致即可。
- 不得以低概率或最终一致性为由削弱认证、安全性、完整性、隐私或不可逆丢失防护。

### 验证与测试

- 测试和测试专用的辅助代码放在独立的测试目录或 `*_test.rs` 文件中。
- 默认不添加任何测试用例，除非评估有明显收益，或是已确认的回归问题。
- 避免“验证表演”，避免无意义的长程E2E测试、技术账本建立、SHA256检查。使用逻辑进行验证，检查哈希值并不能证明逻辑正确性。

### 命名与注释

- 使用常见、清楚的词语和缩写命名变量、编写注释及解释问题，避免晦涩表达和不通顺的语句。
- 为不自解释的函数、字段和逻辑补充必要注释。注释说明原因、所有权、信任、时序和恢复，不复述显而易见的代码。

### 与人类协作

- 保留属于用户或协作者的暂存、未暂存、未跟踪和索引状态，不覆盖无关工作。
- 未经明确要求，绝不执行 `git add`。
- 已暂存内容是用户的 review baseline。后续修复保持 unstaged。
- 用户要求 commit 时，只提交当前 index 中的内容，不隐含 staging。

#### 执行约束

- 用户要求计划时，只调查和制定计划，不修改代码、配置或仓库状态。
- 用户要求实现时，只执行已确认的最小方案，不随意扩大执行范围。
- 将计划、实现、验证、审查、版本控制和发布视为独立阶段。一个阶段的授权不自动授权后续阶段。

## 按规格开发

| 要改动的能力 | 现行规格 |
| --- | --- |
| 创建、加入、身份与本机历史 | [房间与邀请](openspec/specs/rooms/spec.md) |
| 本地发现、NAT、Tracker 和单桥 | [连接](openspec/specs/connectivity/spec.md) |
| 信任、握手、加密、扇出与可靠消息 | [会话协议](openspec/specs/session-protocol/spec.md) |
| 通话、静音、PTT 和负载 | [群组语音](openspec/specs/group-voice/spec.md) |
| 房间文字、图片和临时历史 | [房间聊天](openspec/specs/room-chat/spec.md) |
| 提议、确认和校验 | [文件传输](openspec/specs/file-transfer/spec.md) |
| 采集、播放与恢复 | [屏幕共享](openspec/specs/screen-sharing/spec.md) |
| 发布形式、平台和语言 | [客户端交付](openspec/specs/client-delivery/spec.md) |
| 内存日志、报告导出和隐私 | [诊断](openspec/specs/diagnostics/spec.md) |

1. 改行为前，先读受影响的规格及相关变更。新变更用 `openspec new change <name>`，在提案中列出新增和修改的能力。
2. 在变更目录编写增量规格、设计和任务。修改已有需求时写明完整的新要求，保留仍适用的场景。实现细节和备选方案放在设计里。
3. 逐项实施和验证。只有实际完成的任务才勾选。运行 `openspec validate --all --strict`，并按影响范围验证产品行为。全部完成后再归档，复核合并后的现行规格。

自动更新与签名发布见[变更](openspec/changes/signed-client-updates/proposal.md)和[发布指南](scripts/release/README.md)。日常开发无需配置发布密钥。受支持的直装正式版可在应用内更新，iOS 侧载正式版只检查版本并提示。

根目录的英文、简繁中文、日文和韩文 README 面向开发者，保持语言导航和内容同步。首次下载和安装说明放在[项目主页](site/public/)。在仓库根目录执行 `node site/build.mjs`，打开 `build/site/index.html` 即可离线查看首次发布前的页面。

### RIIR 开发入口

从[重写提案](openspec/changes/rewrite-client-in-rust/proposal.md)了解范围，按[设计](openspec/changes/rewrite-client-in-rust/design.md)和[任务](openspec/changes/rewrite-client-in-rust/tasks.md)推进。增量规格包括[客户端接入](openspec/changes/rewrite-client-in-rust/specs/client-integration/spec.md)、[Apple 平台的连接方式](openspec/changes/rewrite-client-in-rust/specs/connectivity/spec.md)和[移动端交互](openspec/changes/rewrite-client-in-rust/specs/client-delivery/spec.md)。归档时同步更新此入口。

在仓库根目录使用 OpenSpec CLI。未全局安装时，在有 Node.js 22.20+ 的开发机上，可将命令中的 `openspec` 替换为 `npx --yes @fission-ai/openspec@2.4.1`。此工具只用于维护规格。

```sh
openspec list --specs
openspec status --change rewrite-client-in-rust
openspec validate --all --strict
```

## 开发

### 工作区

| 路径 | 职责 |
| --- | --- |
| [bork-core](crates/bork-core/) | 邀请、会话协议、房间状态、拓扑、可靠分片和传输。网络、时钟和磁盘由宿主提供。 |
| [bork-media](crates/bork-media/) | Opus、回声消除、降噪、抖动缓冲和混音。 |
| [bork-engine](crates/bork-engine/) | 命令、快照、配置、设备、网络、文件、全局快捷键及 Windows 原生采集。 |
| [bork-update](crates/bork-update/) | 正式版的版本检查、发布签名验证，以及直装版的下载和安装前校验。 |
| [bork-desktop](crates/bork-desktop/) | egui、eframe、wgpu 桌面应用及视频解码显示。 |
| [bork-ffi](crates/bork-ffi/) | 移动宿主的 UniFFI 接口及绑定生成器。 |
| [mobile](mobile/) | Kotlin Multiplatform 共享模型与平台宿主。Android 使用 Compose 和 Material 3，iOS 使用 SwiftUI 和 UIKit。 |
| [site](site/) | Bork 静态主页。部署时核对签名清单和附件信息，默认通过 GitHub Releases 直链下载。 |
| [packaging](packaging/) 和 [scripts](scripts/) | 各平台清单、构建脚本和打包检查。图标源文件在 [assets/brand](assets/brand/)。 |
| [tracker](tracker/) | 独立的 Tracker 服务，客户端构建无需安装它的依赖。 |

### 桌面

使用稳定版 Rust、CMake、C/C++ 编译器和目标系统 SDK。在本机原生环境中构建。Cargo 会调用 CMake 编译内置的 libopus，用户运行客户端无需 CMake。仅开发协议和房间状态机时可直接运行 `cargo test --locked -p bork-core`。

Windows 使用 MSVC 和 Windows SDK，打包脚本使用 PowerShell 7。macOS 使用 Xcode。Linux 需要系统字体、图形驱动及 X11 或 Wayland 环境。文件选择和全局 PTT 使用系统门户。构建工具链不依赖 Go、Wails、Node.js 或移动 SDK。

```sh
cargo run --locked -p bork-desktop
cargo run --locked -p bork-engine --example headless
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

- GNU Make 提供 `make dev`、`make test`、`make check` 和 `make build`。发布产物在 `build/bin`。版本默认取自 Git，可指定 `VERSION`。
- `make test` 包含双人丢包恢复和三人同时下载的首片选择。调整语音、文件调速或转发策略时，可用 `make test-network` 单独运行[四人弱网回归](crates/bork-engine/src/network/endpoint/calls_test.rs)和[大房间负载测试](crates/bork-core/tests/room.rs)。用相同场景和种子对比改动前后的逐路延迟、缺帧、码率恢复和文件交付。模拟使用虚拟时钟和内存文件，结果不含设备与磁盘等待。
- Windows 的 `make build` 会检查 EXE 的 x64 架构和 DLL 导入表。通过后只输出 `build/bin/bork.exe`。
- Windows 默认使用 DX12。排查图形驱动问题时，可以在启动前指定 `WGPU_BACKEND=vulkan` 或 `WGPU_BACKEND=gl`。
- Linux 的最低 glibc 版本取决于构建环境。要兼容较旧的发行版，使用对应的系统库构建，并用 `readelf --version-info` 检查产物。本次 x86_64 验证包需要 glibc 2.35 或更高版本。
- macOS 的 `make package-mac` 生成 `Bork.app`，默认使用临时签名。指定 `CODESIGN_IDENTITY` 可更换签名身份。签名与公证分开处理。
- `--version` 输出版本。Windows 版是图形程序。在 PowerShell 脚本中用 `$version = .\build\bin\bork.exe --version | Out-String` 等待输出，直接赋值可能提前返回。
- 无窗口示例在本机回环地址加入同一房间。互通测试使用 [Go 基线生成的邀请和握手报文](crates/bork-core/tests/go_interop.rs)。硬件测试和需要局域网权限的测试按需单独运行。

### 移动端

使用 JDK 21、Gradle 8.13 和本机 Rust 工具链。两个构建入口都会先在宿主生成 [UniFFI](crates/bork-ffi/) 绑定，生成代码放在 `build/bindings`。只更新绑定时可运行 `make mobile-bindings`。

- Android 需要 Android SDK 36、NDK 28.2.13676358 和 cargo-ndk。设置 `ANDROID_HOME`、`ANDROID_NDK_HOME`。运行 `rustup target add aarch64-linux-android x86_64-linux-android` 和 `make android`。产物 `build/bin/Bork-debug.apk` 使用调试签名，包含 ARM64 与 x86_64。x86_64 还需宿主 libclang，必要时设置 `LIBCLANG_PATH`。仅构建 ARM64 时可省略 x86_64 工具链并运行 `make android ANDROID_ABIS=arm64-v8a`。
- iOS 需要 Apple 芯片 Mac 和 Xcode。运行 `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`。`make ios` 构建 ARM64 模拟器应用。`make ios IOS_SDK=iphoneos` 构建未签名设备应用。两者分别位于 `build/bin/iphonesimulator` 和 `build/bin/iphoneos`，真机安装需开发者签名与描述文件。
- Apple 包使用 `BUNDLE_SHORT_VERSION` 和 `BUNDLE_VERSION`。Android 使用 `BORK_VERSION` 和 `BUNDLE_VERSION`。脱离 Git 构建时显式设置这些变量。

### 配置

所有平台都在同一目录下使用 `config.yml` 和 `preference.yml`。两个文件都使用 YAML。桌面端使用以下用户配置目录，移动或替换程序不会改变这个目录。

- Windows 使用 `%LocalAppData%\bork\`。
- macOS 使用 `~/Library/Application Support/bork/`。
- Linux 使用 `${XDG_CONFIG_HOME:-~/.config}/bork/`。

移动端使用应用私有目录。Android 使用 `noBackupFilesDir`，iOS 使用沙盒内的 `Library/Application Support/bork/`。

`preference.yml` 由客户端自动保存，包含昵称、偏好、音频设置和最近六个房间的邀请。文件不存在时，客户端使用默认偏好，最近房间为空。此文件包含入房凭证，不要把它附到诊断报告中。

`config.yml` 保存网络配置。首次启动时写入以下完整默认配置：

```yaml
network:
  udp_listen: '[::]:0'
  stun_servers:
    - stun.cloudflare.com:3478
    - stun.miwifi.com:3478
  tracker_urls:
    - https://bork-pex.iii.moe/announce
  port_mapping: true
```

- 空的 `stun_servers` 列表会禁用公共 STUN 服务。
- 空的 `tracker_urls` 列表会禁用公共 Tracker 服务。
- 将 `port_mapping` 设为 `false` 会禁用网关端口映射。iOS 使用 Bonjour 发现局域网成员，网关映射只尝试 PCP 和 NAT-PMP。
- PCP、NAT-PMP 和 UPnP 都不可用时，Bork 仍会使用 STUN 候选地址和 Tracker 尝试同时 UDP 打洞。STUN 取得可向 Tracker 公告的公网地址后，网关映射失败只在诊断中显示。
- 客户端按 IP 和端口去重，向每个已配置的 Tracker 公告全部有效公网端点。网卡地址变化后会刷新本地发现和 STUN。IPv4 网络变化时重新申请网关映射。
- 自带 Tracker 每个房间保留最多 500 条注册。同一成员在同一 IP 上的不同端口独立续约和撤销。旧版 Tracker 仍会覆盖同 IP 的端口，需单独升级。实现取舍见[穿透改进](openspec/changes/improve-nat-traversal/design.md)。
- 对 Tracker 返回的 IPv4 地址，客户端优先探测原端口。每条有效地址最多尝试三轮相邻端口预测，重复公告保留已用轮数。客户端每两秒最多尝试一轮，诊断显示尝试轮数和进入低优先级队列的包数。
- 如果自动端口映射和 UDP 打洞都失败，可将 `udp_listen` 改为固定端口（例如 `'[::]:40000'`），并在路由器上手动转发同一个 UDP 端口。在运营商共享出口下，仅转发家用路由器的端口可能仍无法入站。可尝试可入站的 IPv6、更换网络，或让能同时直连双方的成员加入房间。
- 默认 Tracker 可看到派生的 tracker hash、派生的 20 字节 tracker `peer_id`、候选地址和源地址，但无法获取 `RoomSeed`、房间状态或媒体明文；tracker `peer_id` 由本次入房的 `PeerID` 派生。
- 运行日志只保存在本次进程的内存中，[队列](crates/bork-engine/src/logging.rs)满时淘汰最旧的记录。需要排查问题时，在退出前使用“设置 → 诊断 → 另存为…”保存 UTF-8 文本报告。离房后仍可导出近期日志。
- 报告包含当前连接状态和近期日志，可能含本机和其他成员的 IP 地址。请仅与可信的人分享。不要记录邀请、房间密钥、Tracker 路径和查询参数或本机文件路径。

### 名词表

| 名词 | 含义 |
| --- | --- |
| `PeerID` | 一次入房期间随机生成的 16 字节成员标识。Rust 代码使用 `PeerId`。 |
| `SessionID` | 点对点会话的 16 字节随机标识，由 PeerID 较小的一方生成，绑定到双方的 Session Hello。 |
| `StreamID` | 一路 Room Datagram 媒体流的标识。 |
| `PacketSequence` | Session 包或 Room Datagram 的包级序号，用于 nonce 和重放检查。 |
| `FragmentSequence` | Reliable 分片的确认序号。 |
| `MediaUnitID` | 媒体载荷标识。语音使用采样位置，屏幕视频使用 chunk 序号。 |
