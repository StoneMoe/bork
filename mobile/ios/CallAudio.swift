import AVFoundation
import UIKit

final class CallAudio: NSObject {
    private unowned let host: MobileHost
    private let session = AVAudioSession.sharedInstance()
    private var foreground = false
    private var active = false
    private var captureAllowed = false
    private var requestOnEnter = false

    init(host: MobileHost) {
        self.host = host
        super.init()
        let center = NotificationCenter.default
        center.addObserver(self, selector: #selector(interrupted),
                           name: AVAudioSession.interruptionNotification, object: session)
        center.addObserver(self, selector: #selector(routeChanged),
                           name: AVAudioSession.routeChangeNotification, object: session)
        center.addObserver(self, selector: #selector(reset),
                           name: AVAudioSession.mediaServicesWereResetNotification, object: session)
    }

    private var granted: Bool {
        if #available(iOS 17, *) {
            return AVAudioApplication.shared.recordPermission == .granted
        } else {
            return session.recordPermission == .granted
        }
    }

    func enter() {
        requestOnEnter = true
        if foreground { resume() }
    }

    func resume() {
        foreground = true
        guard host.model.inRoom, !active || granted != captureAllowed else { return }
        if granted { host.model.permissionDenied(value: false) }
        activate(capture: granted)
        if requestOnEnter {
            requestOnEnter = false
            requestMicrophone()
        }
    }

    func leave() {
        suspendAudio()
        requestOnEnter = false
    }

    func background(_ enabled: Bool) {
        guard host.model.inRoom, foreground else { return }
        if enabled && !active {
            host.model.notifyUser(code: "audio")
            return
        }
        host.model.backgroundChanged(enabled: enabled)
    }

    func pause() {
        foreground = false
        if !host.model.keepCall { suspendAudio() }
    }

    private func suspendAudio() {
        host.model.cancelMicrophone()
        guard active else { return }
        active = false
        host.setAudio(false, capture: false)
        try? session.setActive(false, options: .notifyOthersOnDeactivation)
    }

    private func activate(capture: Bool) {
        do {
            if capture {
                try session.setCategory(.playAndRecord, mode: .voiceChat,
                                        options: [.defaultToSpeaker, .allowBluetoothHFP, .mixWithOthers])
            } else {
                try session.setCategory(.playback, options: [.mixWithOthers])
            }
            // 蓝牙和共享路由可以使用其他采样率或周期，转换由设备层处理。
            try? session.setPreferredSampleRate(48_000)
            try? session.setPreferredIOBufferDuration(0.010)
            try session.setActive(true)
            captureAllowed = capture
            active = true
            host.setAudio(true, capture: capture)
        } catch {
            suspendAudio()
            host.model.backgroundChanged(enabled: false)
            host.model.notifyUser(code: "audio")
        }
    }

    func requestMicrophone() {
        guard foreground && host.model.inRoom else { return }
        if granted {
            if !active || host.model.audioFailed { activate(capture: true) }
            if active { host.model.enableMicrophone() }
            return
        }
        let handle: @MainActor @Sendable (Bool) -> Void = { [weak self] in self?.permission($0) }
        let reply: @Sendable (Bool) -> Void = { allowed in
            DispatchQueue.main.async { handle(allowed) }
        }
        if #available(iOS 17, *) { AVAudioApplication.requestRecordPermission(completionHandler: reply) }
        else { session.requestRecordPermission(reply) }
    }

    private func permission(_ allowed: Bool) {
        host.model.permissionDenied(value: !allowed)
        guard foreground, host.model.inRoom, active, allowed else { return }
        activate(capture: true)
        if active { host.model.enableMicrophone() }
    }

    @objc private func interrupted(_ notification: Notification) {
        guard let raw = notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt else { return }
        let options = notification.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0
        let canResume = AVAudioSession.InterruptionOptions(rawValue: options).contains(.shouldResume)
        DispatchQueue.main.async { [self] in
            if raw == AVAudioSession.InterruptionType.began.rawValue {
                suspendAudio()
            } else if canResume, host.model.inRoom, foreground || host.model.keepCall {
                // 中断已经使采集静音。即使系统允许恢复，也只恢复设备。
                activate(capture: granted)
            }
        }
    }

    @objc private func routeChanged(_ notification: Notification) {
        guard let raw = notification.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt,
              let reason = AVAudioSession.RouteChangeReason(rawValue: raw),
              reason == .newDeviceAvailable || reason == .oldDeviceUnavailable else { return }
        DispatchQueue.main.async { [self] in
            if active { host.setAudio(true, capture: granted) }
        }
    }

    @objc private func reset() {
        DispatchQueue.main.async { [self] in
            if active { activate(capture: granted) }
        }
    }
}
