# 发布 Bork

## 日常发布

在 GitHub 打开 **Actions → 发布 Bork → Run workflow**，保留默认分支 `main`，直接运行。无需填写版本号或选择递增级别。也可以使用 GitHub CLI。

```sh
gh workflow run release.yml --repo StoneMoe/bork --ref main -f github_hosted_apple=false
```

macOS 和 iOS 默认在仓库专用的 Mac mini 上依次构建。发版前可在 [Actions 运行器](https://github.com/StoneMoe/bork/settings/actions/runners)查看 `bork-mac-mini` 是否在线。机器不可用时，勾选「改用 GitHub 托管 Mac 构建 macOS 和 iOS」，或将命令中的 `github_hosted_apple` 改为 `true`。已排队的任务不会自动换机，需要取消当前运行后重新发起。

工作流按 UTC+8 的日期编号。2026 年 12 月 15 日首版是 `2026.1215.1`，同日再次发布为 `2026.1215.2`，次日从 `2026.1216.1` 开始。月日作为一个整数，1 月 5 日写作 `105`。版本在规划作业中确定，构建和审批跨过午夜也会沿用该版本。

当日序号在已有正式标签的最大序号上加一。标签带 `v` 前缀并指向发布提交，例如 `v2026.1215.1`。工作流不会向主分支回写版本提交。若发布前已有相同或更高的正式版本，当前运行会停止。

只允许仓库所有者从默认分支触发和重跑。构建期间若 `main` 已前进，流程会在发布前停止，请从最新提交重新运行。平时不需要本地构建、运行签名工具、手动推标签或上传文件。

在同一次运行中先后批准 `bork-android` 和 `bork-release`。批准前核对触发人、提交和构建结果，拒绝来源不明的请求。发布作业自动执行。

## 谁能运行

[仓库 Actions 策略](https://github.com/StoneMoe/bork/settings/actions/rules/34114)覆盖所有分支和工作流。仅允许 StoneMoe 手动运行（`workflow_dispatch`）和工作流内部调用（`workflow_call`）。发布和下载页只接受 `main`，平台构建只能由发布流程调用。每个作业都检查最初发起人和本次触发人。网页、CLI 和 API 都能以同一账号发起运行，请勿共享账号或令牌。

保留 [main 写入限制](https://github.com/StoneMoe/bork/settings/rules/22384233)，只允许所有者绕过。外部贡献使用 fork 和 PR。合并前审查工作流、构建脚本和依赖，因为下次发布会执行合入的代码。[重跑](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs)沿用原提交。安全规则更新后，请从最新的 `main` 发起新运行。

[个人仓库协作者](https://docs.github.com/en/repositories/managing-your-repositorys-settings-and-features/repository-access-and-collaboration/permission-levels-for-a-personal-account-repository)有写权限，可以在 Actions 之外直接创建 Release，影响首次下载的 `latest` 链接。要保持唯一发布人，请勿添加写入者。

## 首次启用

已配置正式密钥的仓库无需重复初始化。首次使用前，将完整工作流放入默认分支，GitHub 才会显示[手动运行入口](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/manually-run-a-workflow)。

1. 审查[工作流](../../.github/workflows/release.yml)、[构建环境](../../.github/workflows/build-release.yml)和[签名脚本](release.mjs)。将完整改动合并到 `StoneMoe/bork` 的 `main`，启用 Actions。限制谁能合并和直接写入 `main`，特别要审查工作流与构建依赖的改动。为所有者账号启用强二次认证。
2. 在可信机器上安装 Node.js 22.20+、JDK 21 和 GitHub CLI。以仓库所有者登录 `gh auth login`。使用仓库外、只有自己能访问的加密目录，替换下例的路径。**不要把密钥、密码或备份发到聊天、提交到 Git 或放进 Actions 产物。**
3. 在仓库根目录运行第一条命令。它在本机生成长期密钥，显示公钥和证书指纹。将整个目录离线备份后运行第二条命令，向 GitHub 配置发布环境。

```powershell
node scripts/release/setup.mjs prepare "E:\BorkReleaseKeys"
node scripts/release/setup.mjs configure "E:\BorkReleaseKeys"
```

如果已用正式的 Android 直装签名发布过同包名应用，必须沿用原证书。将原密钥导出到备份目录的 `android.p12`，别名为 `bork`，密码与密钥库密码相同，保存在 `android.pass`。同时保留原 `update.pk8`。新渠道如需导入已有 Android 密钥，可在首次生成后、首次配置前替换这两个 Android 文件。重复执行 `prepare` 可核对指纹。切勿用新身份覆盖已有正式渠道。

配置脚本只针对这个仓库，要求管理环境、变量和密钥的权限。它会启用[不可变发行](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases)，使用仅允许 `main` 分支部署的 [GitHub Environments](https://docs.github.com/en/actions/how-tos/deploy/configure-and-manage-deployments/manage-environments)。脚本保留现有环境的审批规则，拒绝切换公钥或在公钥丢失时覆盖原密钥。首次配置中断时使用同一份备份重试。

| 位置 | 用途 |
| --- | --- |
| 仓库变量 | `BORK_UPDATE_KEY` 是编入客户端的 Ed25519 公钥。`BORK_ANDROID_CERT` 固定 APK 的签名证书指纹。 |
| `bork-android` | 只在 APK 签名步骤提供 `BORK_ANDROID_KEYSTORE`、`BORK_ANDROID_PASSWORD`。 |
| `bork-release` | 只在清单签名步骤提供 `BORK_UPDATE_PRIVATE_KEY`。 |
| `bork-publish` | 发布作业仅使用一次运行有效的 GitHub 令牌，拥有仓库内容写权限，不接触签名私钥。 |

配置脚本要求两个签名环境都只由所有者审批。仓库级 Actions 策略和分支规则在 GitHub 仓库设置中独立维护。

## Apple 构建机

专用 Mac 使用仓库级 [自托管运行器](https://docs.github.com/en/actions/how-tos/manage-runners/self-hosted-runners/add-runners)，只注册 `bork-apple` 标签。工作区、工具、缓存和日志在 `~/bork-riir` 下。`~/Library/LaunchAgents/moe.iii.bork.actions.plist` 链接到工作区内的服务配置，登录后启动。构建环境提供 Xcode、Rust、CMake、JDK 21 和 Gradle 8.13。Windows、Linux、Android 以及签名、发布和站点部署均在 GitHub 托管运行器上执行。

任务以服务账号直接在 macOS 上运行，独立工作目录和缓存不提供虚拟机隔离。标签只负责调度。`~/bork-riir/actions/allow-release.sh` 在作业步骤开始前核对仓库、发布入口、分支、首次发起人和本次触发人。

保留外部贡献者 fork PR 的工作流审批。鉴于[自托管运行器的风险](https://docs.github.com/en/actions/reference/security/secure-use#hardening-for-self-hosted-runners)，不要在这台机器上运行外部 PR 或保存发布密钥。机器失去信任时先下线运行器，重新在可信机器上构建后再批准签名。

## 独立下载页

[下载页工作流](../../.github/workflows/downloads.yml)将网页部署到 [bork.iii.moe](https://bork.iii.moe/)。GitHub Pages 已强制使用 HTTPS，默认地址 [stonemoe.github.io/bork/](https://stonemoe.github.io/bork/) 会跳转到该域名。`github-pages` 环境只允许 `main` 分支部署。尚无正式版时只展示平台信息和安装说明。

正式发布完成后，发布工作流会调用下载页工作流。单独修改站点时，合入 `main` 后由所有者手动运行「部署下载页」，或等待下次发布。推送和 PR 都不会自动部署。

构建作业读取最新不可变发行的签名清单和附件信息，校验清单签名、版本及四个直装包和 IPA 的大小和摘要。旧版的清单和附件都没有 IPA 时，站点仍显示 iOS 安装指南，隐藏 IPA 下载按钮。Pages 只托管网页资源。

四个直装平台的主按钮直接下载。iPhone 和 iPad 上的主按钮打开安装指南，用户可以先选择侧载方式，再下载未签名的 IPA。所有文件使用 [GitHub Releases 最新版附件直链](https://docs.github.com/en/repositories/releasing-projects-on-github/linking-to-releases)，例如 [Windows 版 bork.exe](https://github.com/StoneMoe/bork/releases/latest/download/bork.exe)。发布时保持附件名不变。浏览器需能访问 GitHub 及其附件存储域名。新版发布后，直链可能比页面显示的版本和大小先更新。

如果同步失败，已公开的版本仍然有效，原站点继续提供服务。排除故障后，在 Actions 中单独运行「部署下载页」，无需再次发布客户端。可使用 `node site/build.mjs` 离线预览空站。已登录 GitHub CLI 且环境中有 `BORK_UPDATE_KEY` 时，执行 `node site/build.mjs --latest` 可在本机验证线上清单和附件信息并生成 `build/site/`。

网页资源使用相对路径，绑定域名无需改客户端或网页。使用子域名时，先在 GitHub 验证域名并在仓库的 **Settings → Pages** 设置自定义域名，然后将子域的 CNAME 指向 `stonemoe.github.io`。按[官方说明](https://docs.github.com/en/pages/configuring-a-custom-domain-for-your-github-pages-site/managing-a-custom-domain-for-your-github-pages-site)确认 DNS 和 HTTPS。上线前在目标网络分别检查页面和实际下载。注意 [GitHub Pages 的流量限制](https://docs.github.com/en/pages/getting-started-with-github-pages/github-pages-limits)。

## 安装与交付

支持应用内更新的桌面和 Android 直装正式版以及 iOS 侧载正式版在启动时从 [GitHub Releases](https://github.com/StoneMoe/bork/releases/latest/download/bork-update.json) 读取签名清单。窗口重新获得焦点或应用回到前台时，距上次检查满 6 小时再检查。上次检查失败时，间隔缩短为 30 分钟。直装版下载时固定版本标签。整个流程独立于下载页。客户端中间构建产物默认保留七天。

| 渠道 | 交付与安装 |
| --- | --- |
| Windows x64 | 仅发布单文件 `bork.exe`。构建时检查 x64 架构和 DLL 导入表。用户确认更新后在原目录替换。 |
| Linux x86_64 | `bork-linux-x86_64` 是原始可执行文件。首次下载后执行 `chmod +x bork-linux-x86_64`，放到自己拥有且不允许其他用户写入的目录。以普通用户运行。系统包由包管理器更新。 |
| macOS ARM64 | 解压 `Bork-macos-arm64.zip`，在可写目录运行完整的 `Bork.app`。更新时验证包签名和标识、交换整个应用包。使用临时签名，尚未接入 Developer ID 和公证。 |
| Android 直装版 | `Bork.apk` 支持 arm64-v8a 和 x86_64。经[系统安装器](https://developer.android.com/google/play/app-updates)校验同包签名。调试签名无法直接升级为正式签名。 |
| iOS 侧载 | iOS 16 及以上的 ARM64 真机可在「设置 → 偏好」手动检查版本。应用只提示新版。用户从下载页的 iOS 安装指南获取 `Bork-ios-unsigned.ipa`，每次自行签名后安装。 |

桌面端的程序和[用户配置目录](../../AGENTS.md#配置)可以位于不同分区。用户确认安装后，客户端在程序旁临时准备新版和回滚文件。安装成功后清理临时目录。配置、偏好和日志始终保存在用户配置目录。

IPA 中的应用位于 `Payload/Bork.app`。Bork 的清单签名用于校验下载的原包。设备安装所需的 Apple 签名和描述文件由用户提供，详见 [Apple 的设备分发说明](https://developer.apple.com/help/account/provisioning-profiles/create-an-ad-hoc-provisioning-profile/)。

首次安装从可信发行页获取。开发版、调试包和 Go 版没有这条更新信任链，需要手动换到第一版正式发行。发布后用两次连续的正式版本验证更新，确认下载、退出房间、安装、重启及偏好保留。

## 安全和故障处理

- 清单覆盖版本、目标文件名、长度和 SHA-256。客户端先验证 Ed25519 签名，再接受更高的正式版本。下载时及交接安装前均核验文件。更新检查仅访问公开发行物，不发送房间邀请或设备标识。
- 构建、签名、发布分属不同作业。发布前会重新验证清单签名和全部发行物（含 IPA），再检查 GitHub 草稿中实际上传的文件。检查失败时不要手工发布草稿。确认草稿来源并清理失败的同名草稿后再试。已发布的错误版本通过更高版本修复。
- 保持不可变发行开启。运行时令牌没有管理权限，发布作业只能在公开后检查最终的不可变状态。若此检查失败，先核对已公开版本，再处理仓库设置。
- 托管方仍能隐藏更新或阻断下载。签名不能抵御已控制受信任分支、签名环境、首次安装来源或用户设备的攻击者。Windows 此流程未做 Authenticode 签名。macOS 临时签名不能替代公证，首次安装可能被 Gatekeeper 拦截。
- 若签名密钥泄露，立即停用发布工作流，撤销环境密钥，调查受影响版本。通过独立可信渠道分发使用新公钥的客户端。服务器不能单方面更换客户端内置公钥。
