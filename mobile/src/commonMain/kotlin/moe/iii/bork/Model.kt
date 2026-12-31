package moe.iii.bork

import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

private const val WEBSITE_URL = "https://bork.iii.moe/"

enum class Page { Home, Settings, Chat }
enum class FileAction { Download, Decide, Retry, Reveal, CancelSend, CancelDownload, None }

interface Host {
    fun dispatch(request: String)
    fun open(page: Page)
    fun back()
    fun microphone()
    fun backgroundCall(enabled: Boolean)
    fun permissions()
    fun saveDiagnostics()
    fun sendFile(room: String, peer: String?)
    fun pickFolder()
    fun showSavedFile(id: String)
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
    val chat: List<ChatMessage>? = null,
)

@Serializable
data class ChatMessage(
    val id: String,
    val author: String,
    val nickname: String,
    val sentAt: Long,
    val text: String,
    val width: Int,
    val height: Int,
    val ready: Boolean,
    val file: String? = null,
    val peer: String? = null, // 本机视角的私聊对方。房间消息没有指定成员。
) {
    val hasPhoto get() = width > 0

    fun startsGroup(previous: ChatMessage?) =
        previous?.author != author || previous.nickname != nickname || kotlin.math.abs(sentAt - previous.sentAt) >= 5 * 60_000
}

@Serializable
enum class UpdateRequired { Local, Peer }

@Serializable
data class Member(
    val id: String,
    val nickname: String,
    val speaking: Boolean,
    val muted: Boolean,
    val playbackMuted: Boolean,
    val direct: Boolean,
    val latency: Long?,
    val updateRequired: UpdateRequired?,
    val screen: String?,
    val screenPaused: Boolean,
) {
    val connected get() = latency != null
}

data class MemberName(val nickname: String, val suffix: String = "") {
    override fun toString() = nickname + suffix
}

data class MemberConnection(
    val text: String,
    val spoken: String = text,
    val warning: Boolean = false,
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
    val shared: Boolean,
    val failure: String? = null,
    val retryable: Boolean = false,
) {
    val incoming get() = !outgoing && status == "offered"
    val sizeText get() = fileSize(size)
    val showProgress get() = transferred < size && (status == "transferring" ||
        (transferred > 0 && (status == "waitingForSource" || status == "queued")))
    val progress get() = transferred.toFloat() / size.coerceAtLeast(1)
}

private sealed interface Export {
    data object Saving : Export
    data object Retry : Export
    data class Saved(val name: String) : Export
}

// 历史同步可能一次收到很多文字。宿主在订阅线程解析，主线程只替换完整状态。
fun decodeState(snapshot: String): State = Json.decodeFromString(snapshot)

class Model(internal val host: Host, snapshot: String, val version: String) {
    internal var changed: (() -> Unit)? = null
    internal var updater: AppUpdater? = null
    val websiteUrl get() = WEBSITE_URL
    val websiteAction get() = state.t("前往官网下载最新版", "Download from Bork’s website")
    val updateInfo get() = updater?.info
    val updateAction: String? get() {
        val info = updateInfo
        if (info?.hasUpdate == true) return state.t("查看更新 ${info.version}", "View update ${info.version}")
        if (state.room?.members?.any { it.updateRequired == UpdateRequired.Local } != true) return null
        return when (info?.phase) {
            null -> state.t("获取最新版", "Get the latest version")
            UpdatePhase.Checking -> info.title(state)
            else -> state.t("检查更新", "Check for updates")
        }
    }

    fun checkUpdate() {
        // 工具栏和设置共用检查结果。已有新版时直接查看，保留下载和安装进度。
        when (updateInfo?.phase) {
            UpdatePhase.Current, UpdatePhase.CheckFailed -> updater?.check()
            else -> Unit
        }
    }
    fun resumeUpdates() { updater?.resume() }
    internal var showingUpdate by mutableStateOf(false)
    var state by mutableStateOf(decodeState(snapshot))
        private set
    internal var notice by mutableStateOf<String?>(null)
    var keepCall by mutableStateOf(false)
        private set
    var denied by mutableStateOf(false)
        private set
    internal var form by mutableStateOf<Form?>(null)
    private val exports = mutableStateMapOf<String, Export>()
    private var choosingFolderFor: Transfer? = null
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

    fun update(next: State) {
        val previous = state
        val room = next.room
        val old = previous.room
        // 同一房间的语音等快照省略未变的聊天。空列表表示清空，切房不可继承。
        state = if (room != null && room.chat == null && old?.id == room.id && old.chat != null) {
            next.copy(room = room.copy(chat = old.chat))
        } else next
        if (roomId != previous.room?.id) {
            chatPeer = null
            privateNames.clear()
            lastRead.clear()
            tunnelDismissed = false
            keepCall = false
            waitingForMic = false
            exports.clear()
            choosingFolderFor = null
        } else if (state.room?.files != previous.room?.files) {
            if (exports.isNotEmpty()) previous.room?.let(::keepPendingExports)
            if (old?.chat !== state.room?.chat) preserveReadState(old?.chat.orEmpty())
        }
        if (!inRoom || audioFailed) waitingForMic = false
        if (!inRoom && previous.room != null && state.issue == "network") notifyUser("network")
        if (inRoom) form = null
        if (waitingForMic && state.audio.capture) enableMicrophone()
        if (state !== previous) changed?.invoke()
    }

    // 引擎可以淘汰已校验的旧记录。系统导出尚未成功时，保留这行和重试所需的文件信息。
    private fun keepPendingExports(previous: Room) {
        val room = state.room ?: return
        val current = room.files.map { it.id }.toSet()
        val removed = exports.keys - current
        if (removed.isEmpty()) return
        val pending = removed.filter { exports[it] !is Export.Saved }
        val files = previous.files.filter { it.id in pending }
        val messages = previous.chat.orEmpty().filter { it.file in pending }
        val chat = messages + room.chat.orEmpty().filterNot { it.file in removed }
        state = state.copy(room = room.copy(files = files + room.files, chat = chat))
        exports.keys.retainAll(current + pending)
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

    var chatPeer by mutableStateOf<String?>(null)
        private set
    private val privateNames = mutableMapOf<String, String>()
    private val lastRead = mutableStateMapOf<String?, String>()
    private val allMessages get() = state.room?.chat.orEmpty()
    val chat get() = allMessages.filter { it.peer == chatPeer }
    private val unreadChats by derivedStateOf {
        allMessages.asReversed().distinctBy { it.peer }
            .filter { it.author != roomId && it.id != lastRead[it.peer] }.map { it.peer }
    }
    val chatUnread get() = unreadChats.isNotEmpty()
    val unreadElsewhere get() = unreadChats.any { it != chatPeer }
    fun unread(peer: String?) = peer in unreadChats

    // 对方离开后仍可查看原对话。只使用本次入房的完整标识切换，同名重进也不会复用私聊。
    val chatPeers get() = (state.room?.members.orEmpty().mapNotNull { if (it.connected) it.id else null } +
        allMessages.mapNotNull { it.peer } + privateNames.keys).distinct()
    private fun member(id: String) = state.room?.members?.find { it.id == id }
    fun leftRoom(id: String) = member(id) == null
    private fun privateNickname(id: String) = member(id)?.nickname ?: privateNames[id] ?:
        allMessages.lastOrNull { it.author == id }?.nickname.orEmpty()
    fun privateName(id: String) = displayName(id, privateNickname(id))
    val chatTitle get() = chatPeer?.let { id -> privateNickname(id).ifBlank { id.take(8) } } ?: state.room?.name.orEmpty()
    val chatTag get() = chatPeer?.let { nameSuffix(it, privateNickname(it)) }
    fun selectChat(peer: String?) {
        if (peer == chatPeer) return
        if (peer != null) member(peer)?.let { privateNames[peer] = it.nickname }
        chatPeer = peer
        changed?.invoke()
    }

    // 文件记录达到上限时，淘汰已读文件后露出的上一条消息仍然是已读。
    private fun preserveReadState(before: List<ChatMessage>) {
        for ((peer, read) in lastRead.toMap()) {
            if (before.lastOrNull { it.peer == peer }?.id != read) continue
            val latest = allMessages.lastOrNull { it.peer == peer } ?: continue
            if (read != latest.id && before.any { it.id == latest.id }) lastRead[peer] = latest.id
        }
    }

    fun memberName(peer: Member) = displayName(peer.id, peer.nickname)
    fun senderName(message: ChatMessage) = displayName(message.author, message.nickname)

    fun memberConnection(peer: Member?): MemberConnection {
        if (peer == null) return MemberConnection(state.t("本机", "You"))
        when (peer.updateRequired) {
            UpdateRequired.Local -> return MemberConnection(state.t("本机版本过低", "Your version is too old"), warning = true)
            UpdateRequired.Peer -> return MemberConnection(state.t("对方版本过低", "Their version is too old"))
            null -> Unit
        }
        val latency = peer.latency ?: return MemberConnection(state.t("恢复连接中", "Reconnecting"))
        val route = if (peer.direct) state.t("直连", "Direct") else state.t("经其他成员转发", "Via a peer")
        val text = "$latency ms"
        return MemberConnection(text, "$route · $text", warning = !peer.direct)
    }

    val roomConnections: String get() {
        val members = state.room?.members ?: return state.t("未加入房间", "Outside a room")
        val direct = members.count { it.connected && it.direct }
        val relayed = members.count { it.connected && !it.direct }
        return state.t("直连 $direct · 转发 $relayed", "$direct direct · $relayed via peers")
    }

    // 只有重名时才显示短编号。标题单独排版编号，窄屏截断昵称时仍能区分接收者。
    private fun nameSuffix(id: String, name: String): String? {
        val room = state.room ?: return null
        if (name.isBlank() || id == room.id) return null
        val duplicate = name == state.nickname ||
            room.members.any { it.id != id && it.nickname == name } ||
            privateNames.any { it.key != id && it.value == name }
        return if (duplicate) "#${id.takeLast(6)}" else null
    }

    private fun displayName(id: String, name: String): MemberName {
        val suffix = nameSuffix(id, name) ?: return MemberName(name.ifBlank { id.take(8) })
        val short = name.take(6).trimEnd { it.isHighSurrogate() }
        return MemberName(short, suffix)
    }

    fun chatPreview(hasDraft: Boolean): String {
        if (hasSaveFailure) return state.t("文件保存失败，请重新选择目录", "Save failed. Choose another folder.")
        // 房间页可能在屏幕共享中可见，不在入口预览私聊正文和文件名。
        unreadChats.firstNotNullOfOrNull { it }?.let {
            val name = privateName(it)
            return state.t("$name 发来私聊", "Private message from $name")
        }
        if (hasDraft && !chatUnread) return state.t("有未发送的草稿", "Unsent draft")
        val last = allMessages.lastOrNull { it.peer == null } ?: return state.t("房间聊天和私聊", "Room and private chats")
        val who = if (last.author == roomId) state.t("我", "You") else senderName(last).toString()
        chatFile(last)?.let { return "$who · ${fileName(it)}" }
        val summary = last.text.substringBefore('\n').ifBlank { state.t("图片", "Photo") }
        return "$who · $summary"
    }
    val chatNote get() = if (chatPeer != null) state.t("仅你和对方可见", "Only visible to the two of you") else state.t(
        "新成员可见近期消息 · 全员离开后清空",
        "New members see recent messages. Chat clears when everyone leaves.",
    )
    val privateChatWarning: String? get() {
        val id = chatPeer ?: return null
        val peer = member(id) ?: return state.t("对方已离开房间", "They left the room")
        return if (peer.connected) null else state.t("对方未连接", "Not connected")
    }

    fun photoStatus(ready: Boolean, failed: Boolean) = when {
        !ready -> state.t("等待图片…", "Waiting for photo…")
        failed -> state.t("无法显示图片", "Photo unavailable")
        else -> state.t("正在打开图片…", "Opening photo…")
    }

    fun readChat(id: String) {
        if (id == lastRead[chatPeer] || id != allMessages.lastOrNull { it.peer == chatPeer }?.id) return
        lastRead[chatPeer] = id
        changed?.invoke()
    }

    // 协议按 Unicode 码点计数。UTF-16 代理对只占一个字符。
    fun chatRemaining(text: String): Int {
        val message = text.trim()
        return 1000 - message.indices.count { i ->
            i == 0 || !message[i].isLowSurrogate() || !message[i - 1].isHighSurrogate()
        }
    }

    fun chatRequest(room: String, peer: String?, text: String) = buildJsonObject {
        put("op", "sendChat")
        put("value", buildJsonObject {
            put("room", room)
            put("peer", peer)
            put("text", text)
        })
    }.toString()

    // 房间文件仍可以从其他来源下载。
    fun senderOffline(file: Transfer) = file.incoming && !file.shared && member(file.peer)?.connected != true

    fun chatFile(message: ChatMessage) = message.file?.let { id -> state.room?.files?.find { it.id == id } }

    fun fileAction(file: Transfer): FileAction = when {
        file.incoming -> if (file.shared) FileAction.Download else FileAction.Decide
        canRetry(file) -> FileAction.Retry
        exports[file.id] is Export.Saved -> FileAction.Reveal
        file.terminal -> FileAction.None
        file.outgoing -> FileAction.CancelSend
        else -> FileAction.CancelDownload
    }

    fun showSavedFile(file: Transfer) {
        if (exports[file.id] is Export.Saved) host.showSavedFile(file.id)
    }

    fun fileDetails(file: Transfer): String {
        if (senderOffline(file)) return state.t("对方未连接", "Not connected")
        val status = transferStatusText(file)
        if (canRetry(file)) return "$status · " + state.t("重试", "Retry")
        if (file.shared && file.outgoing && file.status == "canceled") return status
        if (file.status == "failed" || file.status == "preparing") return status
        return "${file.sizeText} · $status"
    }

    fun sendFile() {
        val room = state.room ?: return
        if (privateChatWarning != null) return notifyUser("disconnected")
        host.sendFile(room.id, chatPeer)
    }

    fun saveFile(file: Transfer) {
        if (senderOffline(file)) return notifyUser("disconnected")
        choosingFolderFor = file
        host.pickFolder()
    }

    fun takeFolderSelection(): Transfer? {
        val selected = choosingFolderFor ?: return null
        choosingFolderFor = null
        val live = state.room?.files?.find { it.id == selected.id } ?: return null
        // 选目录期间，另一名成员可能接替原发送者提供同一份已选文件。
        val offer = if (selected.shared) live.copy(peer = selected.peer) else live
        if (offer != selected) return null
        return live.takeIf { it.incoming || canRetry(it) }
    }

    // 引擎校验、落盘后，文档提供方仍可能拒绝导出。保留可重试状态，直到导出成功或离房。
    fun saving(id: String) {
        exports[id] = Export.Saving
        changed?.invoke()
    }
    fun saveResult(id: String, savedName: String?) {
        exports[id] = if (savedName != null) Export.Saved(savedName) else Export.Retry
        if (savedName == null) notifyUser("saveFailed") else changed?.invoke()
    }
    // 共享下载取消后会重新变成待下载。只有从传输中退回时才释放目录授权，
    // 避免在接受命令刚返回、快照还未更新时清理正在使用的文件。
    fun transferResult(id: String, previous: Room?, registering: Boolean): String? {
        if (previous != null && previous.id != roomId) return "canceled"
        val file = state.room?.files?.find { it.id == id }
        // 重试命令刚返回时，界面可能还停在上次失败的快照。等本轮通知再清理目标。
        if (file?.retryable == true && registering) return null
        if (file?.terminal == true) return file.status
        if (file != null && !file.incoming) return null
        val old = previous?.files?.find { it.id == id } ?: return null
        if (file == null) return "evicted"
        return if (!registering && !old.incoming) "canceled" else null
    }

    // 快照可以合并。若完成和气泡淘汰发生在同一轮，宿主确认已提交文件后再恢复导出所需的记录。
    fun restoreDownload(id: String, previous: Room): Boolean {
        val room = state.room ?: return false
        if (room.id != previous.id) return false
        val file = previous.files.find { it.id == id && !it.outgoing } ?: return false
        val completed = file.copy(
            status = "completed", transferred = file.size, terminal = true, failure = null, retryable = false,
        )
        val messages = previous.chat.orEmpty().filter { it.file == id }
        state = state.copy(room = room.copy(
            files = listOf(completed) + room.files,
            chat = messages + room.chat.orEmpty().filterNot { it.file == id },
        ))
        return true
    }
    val hasSaveFailure get() = Export.Retry in exports.values
    private fun canRetry(file: Transfer) = file.retryable || exports[file.id] == Export.Retry
    fun showFileError(file: Transfer) = canRetry(file) ||
        (file.status == "failed" && !(file.shared && file.failure == "disconnected"))
    fun fileName(file: Transfer) = (exports[file.id] as? Export.Saved)?.name ?: file.name

    // 接收端引擎完成校验后，系统文档提供方可能仍在保存。
    private fun awaitingExport(file: Transfer) =
        !file.outgoing && file.status == "completed" && exports[file.id] !is Export.Saved

    private fun transferStatusText(file: Transfer) = when {
        exports[file.id] == Export.Retry -> state.t("保存失败", "Save failed")
        file.incoming && file.shared -> state.t("点击下载", "Download")
        file.incoming -> state.t("待接收", "Incoming")
        awaitingExport(file) -> state.t("正在保存", "Saving")
        file.status == "failed" -> state.fileFailure(file)
        file.status == "completed" && !file.outgoing -> state.t("已保存", "Saved")
        file.status == "transferring" && file.size == file.transferred && !file.outgoing ->
            state.t("校验中", "Verifying")
        else -> state.status(file)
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
    "chatBusy" -> t("暂时无法发送消息，请稍后再试", "Chat is busy. Try sending again in a moment.")
    "invalidChat" -> t("无法发送。请检查图片或将消息缩短到 1000 个字符以内", "Check the photo or shorten your message to 1,000 characters.")
    "chatPhoto" -> t("无法读取这张图片，请选择其他图片", "Could not open this photo. Choose another one.")
    "invalidName" -> t("房间名称限 1 到 64 个字符", "Use 1–64 characters for the room name")
    "invalidInvite" -> t("邀请链接无效，请重新复制", "Invalid invite. Copy the link again.")
    "invalidNickname" -> t("昵称最多 32 个字符", "Use at most 32 characters for your nickname")
    "preferencesNotSaved" -> t("无法保存本机偏好和最近房间", "Could not save preferences and recent rooms")
    "file" -> t("无法读取或保存文件", "Could not read or save the file")
    "disconnected" -> t("连接已断开", "Disconnected")
    "network" -> t("无法连接网络，请检查网络设置", "Check your network settings")
    "audio" -> t("声音暂不可用，请检查系统音频设置", "Check your system audio settings")
    "video" -> t("共享已结束或无法播放", "Screen sharing ended or playback failed")
    "diagnosticsFailed" -> t("无法保存诊断报告", "Could not save the diagnostic report")
    "websiteFailed" -> t("无法打开官网，请访问 $WEBSITE_URL", "Could not open the website. Visit $WEBSITE_URL")
    "saveFailed" -> t("保存失败，可在聊天中重新选择目录", "Could not save. Choose another folder in chat.")
    "openFolderFailed" -> t("无法打开文件或保存位置", "Could not open the file or its folder")
    "saved" -> t("已保存文件", "File saved")
    else -> t("操作未完成，请重试", "Could not complete the action. Try again.")
}

private fun State.status(file: Transfer) = when (file.status) {
    "offered" -> t("等待确认", "Waiting")
    "queued" -> t("排队中", "Queued")
    "waitingForSource" -> t("等待来源", "Waiting for source")
    "accepting", "preparing" -> t("准备中", "Preparing")
    "transferring" -> if (file.outgoing) t("发送中", "Sending") else t("下载中", "Downloading")
    "completed" -> t("已发送", "Sent")
    "rejected" -> t("已拒绝", "Declined")
    "canceled" -> t("已取消", "Cancelled")
    else -> t("失败", "Failed")
}

private fun State.fileFailure(file: Transfer) = when (file.failure) {
    "integrity" -> t("文件校验失败", "Integrity check failed")
    "timeout" -> t("传输超时", "Transfer timed out")
    "disconnected" -> if (file.shared) t("暂无来源", "No source available") else t("连接已断开", "Disconnected")
    "tooLarge" -> t("文件超过 1 GiB", "Exceeds 1 GiB")
    "busy" -> t("传输繁忙", "Transfers busy")
    "invalidName" -> t("文件名无效", "Invalid file name")
    "exists" -> t("目标冲突，未覆盖", "Target conflict")
    "missing" -> t("传输已失效", "Transfer expired")
    "io" -> if (file.outgoing) t("读取失败", "Read failed") else t("保存失败", "Save failed")
    else -> t("传输失败", "Transfer failed")
}
