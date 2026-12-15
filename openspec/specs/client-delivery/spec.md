# 客户端交付与界面语言

## Purpose

规定用户如何取得、启动并使用 Bork 客户端，覆盖桌面发布形式、平台运行时依赖和中英文界面切换。开发工具与构建步骤见仓库开发指南。

## Requirements

### Requirement: 自动跟随系统界面语言

客户端 SHALL 默认使用“自动”，在首次渲染前获取当前用户的界面首选语言，不使用日期或数字区域设置替代。所有 zh 变体映射到简体中文，其他语言使用英文。

#### Scenario: 系统语言和区域不同

- **WHEN** 界面首选语言为繁体中文，日期格式为英语
- **THEN** 首屏显示简体中文

#### Scenario: 自动模式下更改语言

- **WHEN** 系统语言改为非中文后客户端重新获得焦点或收到语言变化通知
- **THEN** 重新读取首选语言并切换到英语

### Requirement: 本地语言偏好

客户端 SHALL 提供“自动”“简体中文”和“English”，手动选择立即生效并保存到本机。原生文件选择与保存对话框标题跟随当前有效语言。

#### Scenario: 手动选择后重启

- **WHEN** 用户手选 English，系统界面语言仍为中文并重启客户端
- **THEN** 客户端继续使用英文，不随系统语言变化

#### Scenario: 恢复自动

- **WHEN** 用户切回自动
- **THEN** 清除手动偏好，立即重新读取系统界面语言并恢复跟随

### Requirement: Windows 单文件交付

Windows 版 SHALL 只交付 x64 单文件 `bork.exe`，无需安装器、相邻 DLL 或额外文件。构建产物只允许使用受支持系统自带的运行依赖，静态链接所需的外部运行库。

#### Scenario: 验证直接下载版

- **WHEN** 生成的 EXE 架构不是 x64，读取导入表失败，或发现 `libgcc_s_seh-1.dll`、`libgcc_s_dw2-1.dll`、`libgcc_s_sjlj-1.dll`、`libstdc++-6.dll`、`libwinpthread-1.dll` 或其他需额外分发的依赖
- **THEN** 拒绝发布该产物，即使开发机恰好安装了这些运行库

#### Scenario: 发布 Windows 客户端

- **WHEN** 完成 Windows 发布构建
- **THEN** Windows 构建产物只包含通过检查的 `bork.exe`

### Requirement: 桌面原生界面与独立构建

Windows、macOS 和 Linux 桌面客户端 SHALL 共用原生界面。启动、入房、通话、设置、屏幕预览和观看共享均不依赖浏览器或 WebView。桌面客户端可独立构建，无需网页前端工具链。

#### Scenario: 首次运行 Windows 版

- **WHEN** 用户在受支持的 Windows 电脑上首次打开 `bork.exe`
- **THEN** 客户端直接显示大厅，无需另行下载或安装界面运行时

#### Scenario: 独立构建桌面客户端

- **WHEN** 开发者已安装目标平台所需的 Rust、原生构建工具、系统 SDK 和媒体依赖
- **THEN** 可以单独构建桌面客户端，无需安装 Go、Wails 或 Node.js，也无需构建移动端、Tracker 或生成网页资源
