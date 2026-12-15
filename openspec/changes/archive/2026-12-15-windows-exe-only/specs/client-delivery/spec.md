## REMOVED Requirements

### Requirement: Windows 发布物

**Reason**: 旧要求同时规定直装和商店两种发布物。Windows 统一使用单文件 EXE，依赖检查也需要覆盖不同编译器产生的运行库。
**Migration**: 旧商店用户从发行页下载一次 `bork.exe`。后续正式版在应用内更新。

## ADDED Requirements

### Requirement: Windows 单文件交付

Windows 版 SHALL 只交付 x64 单文件 `bork.exe`，无需安装器、相邻 DLL 或额外文件。构建产物只允许使用受支持系统自带的运行依赖，静态链接所需的外部运行库。

#### Scenario: 验证直接下载版

- **WHEN** 生成的 EXE 架构不是 x64，读取导入表失败，或发现 `libgcc_s_seh-1.dll`、`libgcc_s_dw2-1.dll`、`libgcc_s_sjlj-1.dll`、`libstdc++-6.dll`、`libwinpthread-1.dll` 或其他需额外分发的依赖
- **THEN** 拒绝发布该产物，即使开发机恰好安装了这些运行库

#### Scenario: 发布 Windows 客户端

- **WHEN** 完成 Windows 发布构建
- **THEN** Windows 构建产物只包含通过检查的 `bork.exe`
