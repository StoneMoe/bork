## Why

普通用户需要从一个网址找到适合自己的 Bork 安装包。仓库首页继续服务开发者。第一次下载不应要求用户了解 GitHub 的附件、构建或签名流程。

## What Changes

- 独立下载页按设备推荐平台，提供手动选择和简短安装说明。
- GitHub Pages 只托管网页资源。用户从页面直接下载 GitHub Releases 的最新正式版附件，换绑页面域名不影响下载地址。
- 根目录的英文与中日韩文 README 只介绍架构、构建、测试和开发文档。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `client-delivery` — 新增首次下载入口，区分尚未发布和已有正式版。

## Impact

影响公开发行流程、静态站点和仓库文档。客户端更新源、签名密钥和 Tracker 均不变。
