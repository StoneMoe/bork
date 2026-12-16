## Why

桌面端的网络配置和用户偏好已经共用用户配置目录，但文件名没有直接说明用途。应明确偏好文件的位置，让用户移动或替换程序时不会携带房间凭证。

## What Changes

- 桌面端将偏好、音频设置和最近房间保存在用户配置目录的 `preference.yml`，与同目录的 `config.yml` 统一使用 YAML 格式。
- 配置、偏好和日志与程序分开存放。安装更新时允许在程序旁临时准备新版和回滚文件。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `client-delivery` 增加桌面用户配置目录与偏好文件的约束。

## Impact

桌面存储、配置说明与验证。移动端继续使用各自的沙盒。
