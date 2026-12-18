package moe.iii.bork

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

enum class Page { Home, Settings, Files }

interface Host {
    fun dispatch(request: String)
    fun open(page: Page)
    fun back()
    fun microphone()
    fun permissions()
    fun share()
    fun saveDiagnostics()
    fun sendFile(peer: String)
    fun saveFile(transfer: String, name: String)
    fun watch(peer: String)
}

@Serializable
data class State(
    val nickname: String,
    val muted: Boolean,
    val playbackMuted: Boolean,
    val chinese: Boolean,
    val theme: String,
    val language: String,
    val recent: List<Recent>,
    val room: Room?,
    val audio: Audio,
    val issue: String?,
) {
    fun t(zh: String, en: String) = if (chinese) zh else en
}

@Serializable
data class Recent(val id: String, val name: String)

@Serializable
data class Audio(
    val running: Boolean,
    val capture: Boolean,
    val speaking: Boolean,
    val level: Int,
    val clipped: Boolean,
    val echo: Boolean,
    val noise: Boolean,
    val normalize: Boolean,
    val inputGain: Int,
    val outputGain: Int,
)

@Serializable
data class Room(
    val id: String,
    val name: String,
    val stage: String,
    val members: List<Member>,
    val files: List<Transfer>,
)

@Serializable
data class Member(
    val id: String,
    val nickname: String,
    val speaking: Boolean,
    val muted: Boolean,
    val playbackMuted: Boolean,
    val direct: Boolean,
    val latency: Long?,
    val screen: String?,
)

@Serializable
data class Transfer(
    val id: String,
    val peer: String,
    val outgoing: Boolean,
    val name: String,
    val status: String,
    val size: Long,
    val transferred: Long,
    val terminal: Boolean,
) {
    val incoming get() = !outgoing && status == "offered"
}

enum class Export { Saving, Retry }

// 快照只在主线程替换。页面重建时宿主可直接注入新模型，不需要重新入房。
class Model(internal val host: Host, snapshot: String, val version: String) {
    internal var changed: (() -> Unit)? = null
    internal var updater: AppUpdater? = null
    val updateInfo get() = updater?.info
    fun checkUpdate() { updater?.check() }
    fun resumeUpdates() { updater?.resume() }
    internal var showingUpdate by mutableStateOf(false)
    var state by mutableStateOf(Json.decodeFromString<State>(snapshot))
        private set
    internal var notice by mutableStateOf<String?>(null)
    var denied by mutableStateOf(false)
        private set
    internal var form by mutableStateOf<Form?>(null)
    internal val exports = mutableStateMapOf<String, Export>()
    private var waitingForMic = false
    val roomId get() = state.room?.id
    val inRoom get() = roomId != null
    val audioFailed get() = state.issue == "audio"
    val isChinese get() = state.chinese

    fun update(snapshot: String) {
        val previous = state
        state = Json.decodeFromString<State>(snapshot)
        if (roomId != previous.room?.id) exports.clear()
        if (!inRoom || audioFailed) waitingForMic = false
        if (!inRoom && previous.room != null && state.issue == "network") notifyUser("network")
        if (inRoom) form = null
        if (waitingForMic && state.audio.capture) enableMicrophone()
        if (state !== previous) changed?.invoke()
    }

    // 从仅播放切到双工时，系统授权成功可能早于音频设备启动。
    fun enableMicrophone() {
        waitingForMic = inRoom && !state.audio.capture
        if (inRoom && state.audio.capture) set("mute", false)
    }

    fun cancelMicrophone() { waitingForMic = false }
    fun permissionDenied(value: Boolean) {
        denied = value
        changed?.invoke()
    }
    fun notifyUser(code: String) {
        notice = code
        changed?.invoke()
    }
    fun takeNotice(): String? = notice.also { notice = null }
    fun message(code: String) = state.message(code)
    fun systemLanguage(value: String) = send("systemLanguage", value)
    // 引擎校验、落盘后，文档提供方仍可能拒绝导出。保留可重试状态，直到导出成功或离房。
    fun saving(id: String) {
        exports[id] = Export.Saving
        changed?.invoke()
    }
    fun saveResult(id: String, success: Boolean) {
        if (success) {
            exports.remove(id)
            notifyUser("saved")
        } else {
            exports[id] = Export.Retry
            notifyUser("saveFailed")
        }
    }
    fun transferStatus(id: String): String? = state.room?.files?.find { it.id == id }?.status
    val hasSaveFailure get() = Export.Retry in exports.values
    fun exportState(id: String) = exports[id]
    fun transferStatusText(file: Transfer) = when (exports[file.id]) {
        Export.Saving -> state.t("正在保存", "Saving")
        Export.Retry -> state.t("保存失败", "Save failed")
        null -> state.status(file.status)
    }

    fun send(op: String, value: String) = command(op, JsonPrimitive(value))
    fun set(op: String, value: Boolean) = command(op, JsonPrimitive(value))
    fun gain(op: String, value: Int) = command(op, JsonPrimitive(value))
    fun leave() = command("leave", null)
    private fun command(op: String, arg: JsonPrimitive?) {
        host.dispatch(buildJsonObject {
            put("op", op)
            arg?.let { put("value", it) }
        }.toString())
    }
}

internal enum class Form { Create, Join }

internal fun State.message(code: String) = when (code) {
    "invalidName" -> t("房间名称限 1 到 64 个字符", "Use 1–64 characters for the room name")
    "invalidInvite" -> t("邀请链接无效，请重新复制", "Invalid invite. Copy the link again.")
    "invalidNickname" -> t("昵称最多 32 个字符", "Use at most 32 characters for your nickname")
    "preferencesNotSaved" -> t("无法保存本机偏好和最近房间", "Could not save preferences and recent rooms")
    "file" -> t("无法读取或保存文件", "Could not read or save the file")
    "network" -> t("无法连接网络，请检查网络设置", "Check your network settings")
    "audio" -> t("声音暂不可用，请检查系统音频设置", "Check your system audio settings")
    "video" -> t("共享已结束或无法播放", "Screen sharing ended or playback failed")
    "diagnosticsFailed" -> t("无法保存诊断报告", "Could not save the diagnostic report")
    "saveFailed" -> t("保存失败，可在文件传输中重新选择目录", "Could not save. Choose another folder in File transfers.")
    "saved" -> t("已保存文件", "File saved")
    else -> t("操作未完成，请重试", "Could not complete the action. Try again.")
}

internal fun State.status(code: String) = when (code) {
    "offered" -> t("等待接收", "Pending")
    "accepting", "preparing" -> t("准备中", "Preparing")
    "transferring" -> t("传输中", "Transferring")
    "waiting" -> t("等待确认", "Awaiting confirmation")
    "completed" -> t("已完成", "Completed")
    "rejected" -> t("已拒绝", "Declined")
    "canceled" -> t("已取消", "Cancelled")
    else -> t("失败", "Failed")
}
