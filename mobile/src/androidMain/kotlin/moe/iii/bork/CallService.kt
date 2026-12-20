package moe.iii.bork

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder

// 仅维持用户当前选择的通话。进程重建后不自动入房或开麦。
class CallService : Service() {
    private val app get() = application as BorkApplication

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (!app.ready || !app.model.inRoom || !app.model.keepCall) {
            stopSelf(startId)
            return START_NOT_STICKY
        }
        try {
            val notice = notification()
            if (Build.VERSION.SDK_INT >= 29) {
                var types = ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
                if (Build.VERSION.SDK_INT >= 30 && app.audio.permission) {
                    types = types or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
                }
                startForeground(1, notice, types)
            } else {
                startForeground(1, notice)
            }
        } catch (_: RuntimeException) {
            app.audio.backgroundFailed()
            stopSelf(startId)
        }
        return START_NOT_STICKY
    }

    private fun notification(): Notification {
        val state = app.model.state
        val channel = NotificationChannel("voice", state.t("语音通话", "Voice calls"),
            NotificationManager.IMPORTANCE_LOW)
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        val intent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP
        }
        val open = PendingIntent.getActivity(this, 0, intent, PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, channel.id)
            .setSmallIcon(R.drawable.ic_voice)
            .setContentTitle(state.t("Bork 通话中", "Bork call in progress"))
            .setContentText(state.t("轻点返回房间", "Tap to return to the room"))
            .setContentIntent(open).setOngoing(true).setOnlyAlertOnce(true).build()
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        if (app.ready) app.audio.background(false)
        stopSelf()
    }
}
