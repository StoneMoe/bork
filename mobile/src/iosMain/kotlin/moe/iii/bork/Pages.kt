package moe.iii.bork

import kotlinx.coroutines.MainScope

// iOS 的宿主与模型同寿命。SwiftUI 在主线程收到通知后读取同一份页面状态。
fun observe(model: Model, read: (String) -> String?, changed: () -> Unit) {
    model.changed = changed
    val initial = read("resume") ?: return
    model.updater = AppUpdater(MainScope(), initial, read, changed)
}
