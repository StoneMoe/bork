package moe.iii.bork

import androidx.compose.runtime.*
import kotlinx.coroutines.*
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

@Serializable
enum class UpdatePhase {
    Checking, Current, Available, Downloading, Ready, CheckFailed, DownloadFailed,
}

@Serializable
data class UpdateInfo(
    val phase: UpdatePhase,
    val version: String,
    val received: Long,
    val size: Long,
) {
    val hasUpdate get() = when (phase) {
        UpdatePhase.Checking, UpdatePhase.Current, UpdatePhase.CheckFailed -> false
        else -> true
    }
    val progress get() = received / size.coerceAtLeast(1).toFloat()
    fun title(state: State) = with(state) {
        when (phase) {
            UpdatePhase.Checking -> t("正在检查更新…", "Checking for updates…")
            UpdatePhase.Current -> t("暂无可用更新", "No update available yet")
            UpdatePhase.CheckFailed -> t("暂时无法检查更新", "Couldn’t check for updates")
            UpdatePhase.Available -> t("发现新版本", "Update available")
            UpdatePhase.Downloading -> t("正在下载更新", "Downloading update")
            UpdatePhase.Ready -> t("更新已就绪", "Update ready")
            UpdatePhase.DownloadFailed -> t("下载未完成", "Download incomplete")
        }
    }
}

internal open class AppUpdater(
    protected val scope: CoroutineScope,
    initial: String,
    private val read: (String) -> String?,
    private val changed: (() -> Unit)? = null,
) {
    var info by mutableStateOf(Json.decodeFromString<UpdateInfo>(initial))
        protected set
    private var progress: Job? = null

    open fun resume() {
        if (progress?.isActive != true) command("state")
    }

    fun check() = command("check")

    protected fun command(action: String) {
        progress?.cancel()
        progress = scope.launch {
            refresh(action)
            while (info.phase == UpdatePhase.Checking || info.phase == UpdatePhase.Downloading) {
                delay(180)
                refresh("state")
            }
        }
    }

    private fun refresh(action: String) {
        val next = Json.decodeFromString<UpdateInfo>(checkNotNull(read(action)))
        if (next == info) return
        info = next
        changed?.invoke()
    }
}
