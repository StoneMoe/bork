package moe.iii.bork

import kotlinx.coroutines.CoroutineScope

// 安装渠道管理更新。这个包不包含安装界面、安装权限或结果接收器。
internal fun BorkApplication.appUpdater(scope: CoroutineScope): AppUpdater? = null
