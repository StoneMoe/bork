## Why

部分用户访问 GitHub 附件时速度过慢或遇到限流。主页需要提供可直接下载同一发行物的其他入口。

## What Changes

保留 GitHub 默认直链。将通过校验的备用来源与默认来源放在同一组下载按钮中。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `client-delivery`：项目主页提供按版本固定的备用下载链接。

## Impact

主页部署同时同步签名清单，客户端使用方式见 signed-client-updates。发布签名流程保持不变。
