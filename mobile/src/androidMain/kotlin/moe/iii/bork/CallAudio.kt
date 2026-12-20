package moe.iii.bork

import android.Manifest.permission.RECORD_AUDIO
import android.content.Intent
import android.content.pm.PackageManager.PERMISSION_GRANTED
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.Looper

// 默认退到后台即暂停。本次通话可以启用前台服务，系统中断仍优先。
internal class CallAudio(private val app: BorkApplication) {
    private val manager = app.getSystemService(AudioManager::class.java)
    val permission get() = app.checkSelfPermission(RECORD_AUDIO) == PERMISSION_GRANTED
    private val main = Handler(Looper.getMainLooper())
    private val focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
        .setAudioAttributes(AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
        .setOnAudioFocusChangeListener({ change ->
            if ((foreground || app.model.keepCall) && app.model.inRoom) {
                when (change) {
                    AudioManager.AUDIOFOCUS_GAIN -> if (!active) activate()
                    AudioManager.AUDIOFOCUS_LOSS -> stop()
                    else -> suspendAudio()
                }
            }
        }, main).build()
    private var foreground = false
    private var active = false
    private var captureAllowed = false
    private var shouldAsk = false
    private var wifi: WifiManager.MulticastLock? = null
    private val restart = Runnable {
        if (active) activate()
    }
    private fun deviceIds() = manager.getDevices(
        AudioManager.GET_DEVICES_INPUTS or AudioManager.GET_DEVICES_OUTPUTS
    ).map { it.id }.toSet()
    private var devices = emptySet<Int>()
    private val routes = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(devices: Array<out AudioDeviceInfo>) = changed()
        override fun onAudioDevicesRemoved(devices: Array<out AudioDeviceInfo>) = changed()
        private fun changed() {
            // 注册时系统会立即列出已有设备。只在设备集合变化后重新打开音频。
            val current = deviceIds()
            if (current == devices) return
            devices = current
            main.removeCallbacks(restart)
            main.postDelayed(restart, 250)
        }
    }

    fun enter() {
        shouldAsk = true
        wifi = app.getSystemService(WifiManager::class.java)?.createMulticastLock("bork-mdns")
        wifi?.acquire()
        if (foreground) start()
    }

    fun leave() {
        stop()
        wifi?.release()
        wifi = null
        shouldAsk = false
    }

    fun resume() {
        foreground = true
        if (permission) app.model.permissionDenied(false)
        if (!app.model.inRoom) return
        if (!active) start()
        else if (permission != captureAllowed) {
            if (app.model.keepCall) background(true)
            activate()
        }
    }

    fun pause() {
        foreground = false
        if (app.model.inRoom && !app.model.keepCall) stop()
    }

    private val service get() = Intent(app, CallService::class.java)

    fun background(enabled: Boolean) {
        if (!enabled) {
            app.model.backgroundChanged(false)
            if (foreground) app.stopService(service) else stop()
            return
        }
        if (!foreground || !active || !app.model.inRoom) {
            app.model.notifyUser("audio")
            return
        }
        // Android 要求在前台启动麦克风服务。用户在后台时不尝试补启动。
        app.model.backgroundChanged(true)
        try {
            app.startForegroundService(service)
        } catch (_: RuntimeException) {
            backgroundFailed()
        }
    }

    fun backgroundFailed() {
        background(false)
        app.model.notifyUser("audio")
    }

    private fun start() {
        if (manager.requestAudioFocus(focus) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
            app.model.notifyUser("audio")
            return
        }
        manager.mode = AudioManager.MODE_IN_COMMUNICATION
        devices = deviceIds()
        manager.registerAudioDeviceCallback(routes, main)
        activate()
        if (shouldAsk) enableMicrophone()
        shouldAsk = false
    }

    private fun activate() {
        active = true
        captureAllowed = permission
        app.audioSession(true, captureAllowed)
    }

    fun requestMicrophone() {
        if (!foreground || !app.model.inRoom) return
        shouldAsk = false
        if (!active) start()
        else if (permission && app.model.audioFailed) app.audioSession(true, true)
        if (active) enableMicrophone()
    }

    private fun enableMicrophone() {
        if (permission) app.model.enableMicrophone()
        else app.activity?.requestAudio?.launch(RECORD_AUDIO)
    }

    fun result(granted: Boolean) {
        app.model.permissionDenied(!granted)
        if (!foreground || !app.model.inRoom || !active || !granted) return
        if (app.model.keepCall) background(true)
        activate()
        app.model.enableMicrophone()
    }

    private fun suspendAudio() {
        active = false
        app.model.cancelMicrophone()
        app.audioSession(false, false)
    }

    private fun stop() {
        if (app.model.keepCall) app.model.backgroundChanged(false)
        app.stopService(service)
        main.removeCallbacks(restart)
        manager.unregisterAudioDeviceCallback(routes)
        if (active) suspendAudio()
        manager.abandonAudioFocusRequest(focus)
        manager.mode = AudioManager.MODE_NORMAL
    }
}
