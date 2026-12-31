package moe.iii.bork

import android.app.Application
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.*
import moe.iii.bork.bindings.Client
import moe.iii.bork.bindings.ClientException

class BorkApplication : Application(), Host {
    companion object {
        @JvmStatic private external fun initVerifier(context: Context)
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val commands = Dispatchers.IO.limitedParallelism(1)
    internal val ready get() = ::client.isInitialized
    internal lateinit var client: Client
    internal lateinit var model: Model
    internal lateinit var audio: CallAudio
    internal lateinit var documents: Documents
    internal var activity: MainActivity? = null
    internal var page by mutableStateOf(Page.Home)
    internal var video by mutableStateOf<String?>(null)
    private val drafts = mutableMapOf<String?, ChatDraft>()
    internal val chatDraft get() = drafts.getOrPut(model.chatPeer) { ChatDraft(model.chatPeer) }

    override fun onCreate() {
        super.onCreate()
        System.loadLibrary("bork_ffi")
        initVerifier(this)
        client = try {
            Client(noBackupFilesDir.absolutePath, resources.configuration.locales[0].toLanguageTag())
        } catch (_: ClientException) {
            // 留下原文件，交给 Activity 说明启动失败。
            return
        }
        val updates = client.subscribe()
        model = Model(this, client.snapshot(), BuildConfig.VERSION_NAME)
        model.updater = appUpdater(scope)
        audio = CallAudio(this)
        documents = Documents(this, scope)
        scope.launch(Dispatchers.IO) {
            updates.use {
                while (isActive) {
                    val change = updates.wait(1000u) ?: continue
                    val next = decodeState(change.snapshot)
                    withContext(Dispatchers.Main) {
                        receive(next)
                        change.warning?.let(model::notifyUser)
                    }
                }
            }
        }
    }

    private fun receive(snapshot: State) {
        val previous = model.state.room
        model.update(snapshot)
        documents.refresh(previous)
        if (previous?.id == model.roomId) return
        drafts.clear()
        back()
        // 快照可能合并掉中间的离房状态。上次的后台授权和音频服务只属于上个房间。
        if (previous != null) {
            video = null
            audio.leave()
        }
        if (model.inRoom) audio.enter()
    }

    override fun dispatch(request: String) {
        scope.launch {
            val error = withContext(commands) { client.execute(request) }
            if (error != null) model.notifyUser(error)
        }
    }

    // 收起聊天页不取消已经确认的发送，结果只作用于原来那份草稿。
    internal fun sendChat(room: String, draft: ChatDraft) {
        if (model.roomId != room || chatDraft !== draft || draft.sending) return
        val text = draft.text
        val photo = draft.photo
        draft.sending = true
        scope.launch {
            val issue = withContext(commands) {
                if (photo == null) client.execute(model.chatRequest(room, draft.peer, text.trim()))
                else client.sendChatImage(room, draft.peer, text.trim(), photo.width.toUShort(), photo.height.toUShort(), photo.bytes)
            }
            if (model.roomId != room) return@launch
            draft.sending = false
            if (issue != null) model.notifyUser(issue)
            else {
                if (draft.text == text) draft.text = ""
                draft.photo = null
            }
        }
    }

    fun audioSession(active: Boolean, capture: Boolean) {
        scope.launch {
            runCatching { withContext(commands) { client.audioSession(active, capture) } }
                .onFailure { model.notifyUser("audio") }
        }
    }

    override fun open(page: Page) { this.page = page }
    override fun back() { page = Page.Home }
    override fun backgroundCall(enabled: Boolean) = audio.background(enabled)
    override fun microphone() = audio.requestMicrophone()
    override fun permissions() {
        activity?.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName")))
    }

    fun shareInvite(link: String) {
        val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, link)
        activity?.startActivity(Intent.createChooser(send, null))
    }

    override fun saveDiagnostics() = documents.saveDiagnostics()

    override fun sendFile(room: String, peer: String?) = documents.pickSource(room, peer)

    override fun pickFolder() {
        activity?.chooseOutput?.launch(null)
    }

    override fun downloadStopped(id: String) = client.downloadStopped(id)
    override fun showSavedFile(id: String) = documents.showSavedFile(id)

    override fun watch(peer: String) { video = peer }
}
