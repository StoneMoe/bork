## Why

普通用户需要从一个网址找到适合自己的 Bork 安装包。仓库首页继续服务开发者。第一次下载不应要求用户了解 GitHub 的附件、构建或签名流程。

## What Changes

- 独立下载页按设备推荐平台，提供手动选择和简短安装说明。
- 页面和最新版直装包通过同一站点提供。使用免费托管，支持以后切换自有域名。
- 根目录的英文与中日韩文 README 只介绍架构、构建、测试和开发文档。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `client-delivery` — 新增首次下载入口，区分尚未发布和已有正式版。

## Impact

影响公开发行流程、静态站点和仓库文档。客户端更新源、签名密钥和 Tracker 均不变。
