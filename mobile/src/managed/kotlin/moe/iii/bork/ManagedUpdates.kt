package moe.iii.bork

import kotlinx.coroutines.CoroutineScope

// 这个构建不包含应用内安装界面、安装权限或结果接收器。
internal fun BorkApplication.appUpdater(scope: CoroutineScope): AppUpdater? = null
