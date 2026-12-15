# 客户端交付与界面语言变更

## MODIFIED Requirements

### Requirement: 桌面客户端运行环境

桌面客户端 SHALL 由同一套界面支持 Windows、macOS 和 Linux。客户端构建、启动、入房、设置及屏幕预览和观看均不依赖浏览器、WebView 或前端脚本构建链。

#### Scenario: Windows 电脑没有 WebView2

- **WHEN** 用户在未安装 WebView2 的受支持 Windows 电脑上打开直接下载版
- **THEN** 无需下载运行时或启动浏览器即可进入房间、通话和观看支持的共享

#### Scenario: 构建桌面客户端

- **WHEN** 开发者具备当前目标的 Rust、原生编译器、系统 SDK 和媒体依赖，未安装 Go、Wails 或 Node.js
- **THEN** 可单独构建桌面客户端，无需构建移动端、Tracker 或生成网页资源

### Requirement: Windows 发布物

Windows 直接下载版 SHALL 只交付 `bork.exe`，无需安装器、相邻 DLL 或额外文件。构建产物只允许使用受支持系统自带的运行依赖，静态链接所需的外部运行库。Microsoft Store 版按商店要求提供 MSIX。

#### Scenario: 验证直接下载版

- **WHEN** 读取生成的 EXE 导入表失败，或发现 `libgcc_s_seh-1.dll`、`libgcc_s_dw2-1.dll`、`libgcc_s_sjlj-1.dll`、`libstdc++-6.dll`、`libwinpthread-1.dll` 或其他需额外分发的依赖
- **THEN** 拒绝发布该产物，即使开发机恰好安装了这些运行库

#### Scenario: 发布商店版本

- **WHEN** 生成 Microsoft Store 提交物
- **THEN** 产物为符合商店要求的 MSIX 包

## ADDED Requirements

### Requirement: 移动端共享页面与平台交互

移动客户端 SHALL 在 Android 和 iOS 复用房间、成员、设置与文件传输页面，使用平台支持的导航、文本输入、权限、分享和文件选择体验。移动界面无需 WebView。

#### Scenario: 使用系统返回

- **WHEN** 用户从房间进入设置后，在 Android 使用系统返回或在 iOS 使用侧滑返回
- **THEN** 平台导航只退回一级，取消手势停留原页，均不离开房间

#### Scenario: 邀请与文件

- **WHEN** 用户主动分享邀请或选择收到文件的保存位置
- **THEN** 使用系统分享或文件选择界面，取消时不发送邀请、不接受文件

#### Scenario: 麦克风权限被拒绝

- **WHEN** 系统拒绝麦克风权限
- **THEN** 界面显示采集不可用并提供系统设置入口，不误报正在发送语音，不阻止用户查看成员或收听可用声音
