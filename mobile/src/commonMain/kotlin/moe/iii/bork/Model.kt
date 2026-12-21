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
    fun backgroundCall(enabled: Boolean)
    fun permissions()
    fun saveDiagnostics()
    fun sendFile(peer: String)
    fun pickFolder()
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
    val playback: Boolean,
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
    val viaTunnel: Boolean,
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
    val screenPaused: Boolean,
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
    val failure: String? = null,
) {
    val incoming get() = !outgoing && status == "offered"
    val sizeText get() = fileSize(size)
    val showProgress get() = (status == "transferring" || status == "waiting") && transferred < size
    val progress get() = transferred.toFloat() / size.coerceAtLeast(1)
    val percent get() = "${transferred * 100 / size.coerceAtLeast(1)}%"
}

private sealed interface Export {
    data object Saving : Export
    data object Retry : Export
    data class Saved(val name: String) : Export
}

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
    var keepCall by mutableStateOf(false)
        private set
    var denied by mutableStateOf(false)
        private set
    internal var form by mutableStateOf<Form?>(null)
    private val exports = mutableStateMapOf<String, Export>()
    private var unchecked by mutableStateOf(emptySet<String>())
    private var choosingFolderFor = emptyList<Transfer>()
    private var waitingForMic = false
    val roomId get() = state.room?.id
    val inRoom get() = roomId != null
    val audioFailed get() = state.issue == "audio"
    val isChinese get() = state.chinese
    private var tunnelDismissed by mutableStateOf(false)
    val showTunnelWarning get() = state.room?.viaTunnel == true && !tunnelDismissed
    val tunnelTitle get() = state.t("入房时检测到公网隧道", "Tunnel detected when joining")
    val tunnelDetail get() = state.t(
        "VPN 或代理可能影响直连或增加通话延迟。如遇问题，可尝试在分流设置中让 Bork 直连。",
        "A VPN or proxy may prevent direct connections or increase call latency. If needed, try excluding Bork from the tunnel.",
    )

    fun dismissTunnelWarning() {
        tunnelDismissed = true
        changed?.invoke()
    }

    fun screenPauseMessage(peer: String): String? {
        if (state.room?.members?.find { it.id == peer }?.screenPaused != true) return null
        return state.t("带宽不足，分享将在网络恢复后继续", "Sharing paused. It will resume automatically.")
    }

    fun update(snapshot: String) {
        val previous = state
        state = Json.decodeFromString<State>(snapshot)
        if (roomId != previous.room?.id) {
            tunnelDismissed = false
            keepCall = false
            waitingForMic = false
            exports.clear()
            unchecked = emptySet()
            choosingFolderFor = emptyList()
        } else if (state.room?.files != previous.room?.files) {
            if (unchecked.isNotEmpty()) unchecked = unchecked.intersect(incomingFiles.map { it.id }.toSet())
            if (exports.isNotEmpty()) keepPendingExports(previous.room?.files.orEmpty())
        }
        if (!inRoom || audioFailed) waitingForMic = false
        if (!inRoom && previous.room != null && state.issue == "network") notifyUser("network")
        if (inRoom) form = null
        if (waitingForMic && state.audio.capture) enableMicrophone()
        if (state !== previous) changed?.invoke()
    }

    // 引擎可以淘汰已校验的旧记录。系统导出尚未成功时，保留这行和重试所需的文件信息。
    private fun keepPendingExports(previous: List<Transfer>) {
        val room = state.room ?: return
        val current = room.files.map { it.id }.toSet()
        val pending = previous.filter { file ->
            file.id !in current && exports[file.id]?.let { it !is Export.Saved } == true
        }
        if (pending.isNotEmpty()) state = state.copy(room = room.copy(files = pending + room.files))
        exports.keys.retainAll(current + pending.map { it.id })
    }

    // 本次通话的选择只保留在内存中，系统拒绝后由宿主撤销。
    fun backgroundChanged(enabled: Boolean) {
        keepCall = inRoom && enabled
        changed?.invoke()
    }

    // 从仅播放切到录音时，系统授权成功可能早于音频设备启动。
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

    val incomingFiles get() = state.room?.files.orEmpty().filter { it.incoming }
    val selectedFiles get() = incomingFiles.filter { isSelected(it.id) }
    val selectedSize get() = fileSize(selectedFiles.sumOf { it.size })
    fun isSelected(id: String) = id !in unchecked
    fun toggleFile(id: String) {
        unchecked = if (isSelected(id)) unchecked + id else unchecked - id
        changed?.invoke()
    }
    fun selectAllFiles(selected: Boolean) {
        unchecked = if (selected) emptySet() else incomingFiles.map { it.id }.toSet()
        changed?.invoke()
    }

    fun saveFile(file: Transfer) = chooseFolder(listOf(file))
    fun saveSelected() = chooseFolder(selectedFiles)

    private fun chooseFolder(files: List<Transfer>) {
        if (files.isEmpty()) return
        // 目录授权只覆盖点击时的文件。选择期间新到的提议留给下一次确认。
        choosingFolderFor = files
        host.pickFolder()
    }

    fun takeFolderSelection(): List<Transfer> {
        val files = choosingFolderFor
        choosingFolderFor = emptyList()
        val current = state.room?.files.orEmpty()
        return files.filter { it in current && (it.incoming || exports[it.id] == Export.Retry) }
    }

    // 引擎校验、落盘后，文档提供方仍可能拒绝导出。保留可重试状态，直到导出成功或离房。
    fun saving(id: String) {
        exports[id] = Export.Saving
        changed?.invoke()
    }
    fun saveResult(id: String, savedName: String?) {
        exports[id] = if (savedName != null) Export.Saved(savedName) else Export.Retry
        notifyUser(if (savedName != null) "saved" else "saveFailed")
    }
    fun transferStatus(id: String): String? = state.room?.files?.find { it.id == id }?.status
    val hasSaveFailure get() = Export.Retry in exports.values
    fun canRetry(file: Transfer) = exports[file.id] == Export.Retry
    fun fileName(file: Transfer) = (exports[file.id] as? Export.Saved)?.name ?: file.name

    // 接收端引擎完成校验后，系统文档提供方可能仍在保存。此时不能移除重试入口。
    fun canDismiss(file: Transfer) = file.terminal &&
        (file.outgoing || file.status != "completed" || exports[file.id] is Export.Saved)

    fun transferStatusText(file: Transfer) = when {
        canRetry(file) -> state.t("保存失败", "Save failed")
        file.terminal && !canDismiss(file) -> state.t("正在保存", "Saving")
        file.status == "failed" -> state.fileFailure(file)
        file.incoming -> state.t("待接收", "Incoming")
        file.status == "transferring" && file.size == file.transferred && !file.outgoing ->
            state.t("校验中", "Verifying")
        else -> state.status(file.status)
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

internal fun fileSize(bytes: Long): String {
    val (scale, unit) = when {
        bytes >= (1L shl 30) -> (1L shl 30) to "GiB"
        bytes >= (1L shl 20) -> (1L shl 20) to "MiB"
        bytes >= 1024 -> 1024L to "KiB"
        else -> return "$bytes B"
    }
    val tenths = bytes * 10 / scale
    return "${tenths / 10}.${tenths % 10} $unit"
}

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
    "offered" -> t("等待对方确认", "Awaiting acceptance")
    "queued" -> t("排队中", "Queued")
    "accepting", "preparing" -> t("准备中", "Preparing")
    "transferring", "waiting" -> t("传输中", "Transferring")
    "completed" -> t("已完成", "Completed")
    "rejected" -> t("已拒绝", "Declined")
    "canceled" -> t("已取消", "Cancelled")
    else -> t("失败", "Failed")
}

private fun State.fileFailure(file: Transfer) = when (file.failure) {
    "integrity" -> t("文件校验失败", "Integrity check failed")
    "timeout" -> t("传输超时", "Transfer timed out")
    "disconnected" -> t("连接已断开", "Disconnected")
    "tooLarge" -> t("文件超过 1 GiB", "Exceeds 1 GiB")
    "busy" -> t("传输繁忙", "Transfers busy")
    "invalidName" -> t("文件名无效", "Invalid file name")
    "exists" -> t("目标冲突，未覆盖", "Target conflict")
    "missing" -> t("传输已失效", "Transfer expired")
    "io" -> if (file.outgoing) t("读取失败", "Read failed") else t("保存失败", "Save failed")
    else -> t("传输失败", "Transfer failed")
}
