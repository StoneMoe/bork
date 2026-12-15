# 客户端交付与界面语言

## Purpose

规定用户如何取得、启动并使用 Bork 客户端，覆盖桌面发布形式、平台运行时依赖和中英文界面切换。开发工具与构建步骤见仓库开发指南。

## Requirements

### Requirement: 桌面客户端运行环境

桌面客户端 SHALL 支持 Windows、macOS 和 Linux。当前界面使用系统 WebView，Windows 直接下载版内嵌 WebView2 引导程序。

#### Scenario: Windows 电脑没有 WebView2

- **WHEN** 用户首次打开直接下载版
- **THEN** 可以由内嵌引导程序安装运行环境，无需在应用旁另附安装文件

### Requirement: Windows 发布物

Windows 直接下载版 SHALL 只交付 `bork.exe`，无需安装器、相邻 DLL 或额外文件。构建必须静态链接 MinGW 的 GCC、C++ 与线程运行库。Microsoft Store 版按商店要求提供 MSIX。

#### Scenario: 验证直接下载版

- **WHEN** 读取生成的 EXE 导入表失败，或发现 `libgcc_s_seh-1.dll`、`libgcc_s_dw2-1.dll`、`libgcc_s_sjlj-1.dll`、`libstdc++-6.dll` 或 `libwinpthread-1.dll`
- **THEN** 拒绝发布该产物

#### Scenario: 发布商店版本

- **WHEN** 生成 Microsoft Store 提交物
- **THEN** 产物为符合商店要求的 MSIX 包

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
