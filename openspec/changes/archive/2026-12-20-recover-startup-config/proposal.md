## Why

桌面启动时，配置解析失败被显示为房间或设备错误。用户只能猜测原因，可能误删整个用户目录，连同有效的音频设置和最近房间记录一起丢失。

## What Changes

显示启动失败原因，允许用户单独重置无法解析的文件并继续启动。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `client-delivery` 桌面启动错误与配置恢复。

## Impact

涉及共享引擎的配置加载和桌面启动界面。移动端交互不变。
