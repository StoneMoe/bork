package moe.iii.bork

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.net.Uri
import android.os.Build
import android.os.ParcelFileDescriptor
import android.provider.Settings
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.IntentCompat
import androidx.lifecycle.Lifecycle
import kotlinx.coroutines.*
import kotlinx.serialization.json.Json

internal fun BorkApplication.appUpdater(scope: CoroutineScope): AppUpdater? =
    if (BuildConfig.DEBUG) null else DirectUpdates.create(this, scope)

private class DirectUpdates private constructor(
    private val app: BorkApplication,
    private val scope: CoroutineScope,
    initial: UpdateInfo,
) : AppUpdater {
    companion object {
        @JvmStatic private external fun updateState(directory: String, action: String): String?
        @JvmStatic private external fun takeApk(): Int

        fun create(app: BorkApplication, scope: CoroutineScope): DirectUpdates? {
            val initial = updateState(app.cacheDir.absolutePath, "resume") ?: return null
            return DirectUpdates(app, scope, Json.decodeFromString(initial))
        }
    }

    override var info by mutableStateOf(initial)
    override var installing by mutableStateOf(false)
    override var installFailed by mutableStateOf(false)
    override var canInstall by mutableStateOf(false)
    private var progress: Job? = null
    private val installer = app.packageManager.packageInstaller
    private var session: Int? = null
    // 系统确认页可以取消。持有已验证的文件描述符，用户重试时无需重新下载。
    private var apk: ParcelFileDescriptor? = null

    override fun resume() {
        canInstall = app.packageManager.canRequestPackageInstalls()
        if (apk == null && !installing) command("resume")
    }

    override fun check() = command("check")
    override fun download() = command("download")

    private fun command(action: String) {
        progress?.cancel()
        progress = scope.launch {
            val dir = app.cacheDir.absolutePath
            info = Json.decodeFromString(checkNotNull(updateState(dir, action)))
            while (info.phase == UpdatePhase.Checking || info.phase == UpdatePhase.Downloading) {
                delay(180)
                info = Json.decodeFromString(checkNotNull(updateState(dir, "state")))
            }
        }
    }

    override fun install() {
        if (installing || app.model.inRoom || info.phase != UpdatePhase.Ready) return
        installFailed = false
        if (!canInstall) {
            val settings = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${app.packageName}"))
            runCatching { app.activity?.startActivity(settings) }.onFailure { app.model.notifyUser("unavailable") }
            return
        }
        installing = true
        scope.launch {
            try {
                val source = apk ?: withContext(Dispatchers.IO) {
                    takeApk().takeIf { it >= 0 }?.let(ParcelFileDescriptor::adoptFd)
                }
                if (source == null) {
                    info = info.copy(phase = UpdatePhase.DownloadFailed)
                    installing = false
                    return@launch
                }
                apk = source
                val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
                params.setAppPackageName(app.packageName)
                params.setSize(info.size)
                if (Build.VERSION.SDK_INT >= 31) {
                    params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED)
                }
                val id = withContext(Dispatchers.IO) { installer.createSession(params) }
                session = id
                withContext(Dispatchers.IO) { commit(id, source) }
            } catch (_: Exception) {
                abandon()
            }
        }
    }

    private fun commit(id: Int, source: ParcelFileDescriptor) {
        installer.openSession(id).use { target ->
            target.openWrite("base.apk", 0, info.size).use { out ->
                ParcelFileDescriptor.AutoCloseInputStream(source.dup()).use { input ->
                    input.channel.position(0)
                    input.copyTo(out)
                }
                target.fsync(out)
            }
            // 系统要回填状态和确认 Intent。回调只指向本应用内未导出的接收器。
            val flags = if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0
            val callback = PendingIntent.getBroadcast(app, id, Intent(app, InstallResult::class.java), flags)
            target.commit(callback.intentSender)
        }
    }

    fun result(intent: Intent) {
        if (session != intent.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1)) return
        val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            confirm(intent)
            return
        }
        session = null
        installing = false
        installFailed = status != PackageInstaller.STATUS_FAILURE_ABORTED && status != PackageInstaller.STATUS_SUCCESS
    }

    private fun confirm(result: Intent) {
        val activity = app.activity
        if (activity == null || !activity.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)
            || !app.model.showingUpdate || app.model.inRoom) {
            abandon()
            return
        }
        val prompt = IntentCompat.getParcelableExtra(result, Intent.EXTRA_INTENT, Intent::class.java)
        runCatching { activity.startActivity(checkNotNull(prompt)) }.onFailure { abandon() }
    }

    private fun abandon() {
        session?.let { runCatching { installer.abandonSession(it) } }
        session = null
        installing = false
        installFailed = true
    }
}

class InstallResult : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val app = context.applicationContext as BorkApplication
        if (app.ready) (app.model.updater as? DirectUpdates)?.result(intent)
    }
}
