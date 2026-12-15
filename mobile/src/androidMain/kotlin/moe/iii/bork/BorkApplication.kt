package moe.iii.bork

import android.app.Application
import android.content.ClipData
import android.content.ClipboardManager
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
                    withContext(Dispatchers.Main) {
                        receive(change.snapshot)
                        change.warning?.let(model::notifyUser)
                    }
                }
            }
        }
    }

    private fun receive(snapshot: String) {
        val previous = model.inRoom
        model.update(snapshot)
        documents.refresh()
        if (previous == model.inRoom) return
        back()
        if (model.inRoom) {
            audio.enter()
        } else {
            video = null
            audio.leave()
        }
    }

    override fun dispatch(request: String) {
        scope.launch {
            val error = withContext(commands) { client.execute(request) }
            if (error != null) model.notifyUser(error)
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
    override fun microphone() = audio.requestMicrophone()
    override fun permissions() {
        activity?.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName")))
    }

    override fun share() {
        val link = client.shareInvite() ?: return
        val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, link)
        activity?.startActivity(Intent.createChooser(send, null))
    }

    override fun copyDiagnostics() {
        scope.launch {
            try {
                val report = withContext(commands) { client.diagnostics() }
                getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("Bork", report))
                model.notifyUser("copied")
            } catch (_: Exception) {
                model.notifyUser("unavailable")
            }
        }
    }

    override fun sendFile(peer: String) {
        documents.sendingTo = peer
        activity?.pickFile?.launch(arrayOf("*/*"))
    }

    override fun saveFile(transfer: String, name: String) {
        documents.receiving = transfer to name
        activity?.chooseOutput?.launch(null)
    }

    override fun watch(peer: String) { video = peer }
}
