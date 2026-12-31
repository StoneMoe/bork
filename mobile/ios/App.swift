import UIKit
import SwiftUI
import BorkUI

@main
final class App: UIResponder, UIApplicationDelegate {
    func application(_ application: UIApplication,
                     configurationForConnecting session: UISceneSession,
                     options: UIScene.ConnectionOptions) -> UISceneConfiguration {
        let config = UISceneConfiguration(name: "Bork", sessionRole: session.role)
        config.delegateClass = Scene.self
        return config
    }

    // 页面和场景可以重建。引擎和音频会话属于本次进程。
    lazy var host = Result { try MobileHost() }
}

final class Scene: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    private var host: MobileHost?

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene, let app = UIApplication.shared.delegate as? App else { return }
        let window = UIWindow(windowScene: scene)
        self.window = window
        switch app.host {
        case .success(let host):
            self.host = host
            window.rootViewController = host.controller
        case .failure:
            let message = UILabel()
            message.textAlignment = .center
            message.backgroundColor = .systemBackground
            message.text = Locale.preferredLanguages.first?.hasPrefix("zh") == true
                ? "无法打开 Bork 本地配置" : "Could not open Bork configuration"
            window.rootViewController = UIViewController()
            window.rootViewController?.view = message
        }
        window.makeKeyAndVisible()
    }

    func sceneWillEnterForeground(_ scene: UIScene) {
        guard let host else { return }
        host.model.systemLanguage(value: Locale.preferredLanguages.first ?? "en")
        host.model.resumeUpdates()
        host.audio.resume()
    }

    func sceneDidEnterBackground(_ scene: UIScene) {
        host?.audio.pause()
    }
}

final class MobileHost: NSObject, Host {
    let client: Client
    private lazy var app = BorkAppModel(host: self)
    lazy var controller = UIHostingController(rootView: BorkRoot(app: app))
    private let commands = DispatchQueue(label: "moe.iii.bork.commands")
    lazy var model = Model(host: self, snapshot: client.snapshot(),
                           version: Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "")
    lazy var audio = CallAudio(host: self)
    private lazy var documents = Documents(host: self)
    private var drafts: [String?: ChatDraft] = [:]
    var chatDraft: ChatDraft {
        let peer = model.chatPeer
        if let draft = drafts[peer] { return draft }
        let draft = ChatDraft(peer: peer)
        drafts[peer] = draft
        return draft
    }

    init(manager: FileManager = .default) throws {
        var data = try manager.url(for: .applicationSupportDirectory, in: .userDomainMask,
                                               appropriateFor: nil, create: true).appendingPathComponent("bork")
        try manager.createDirectory(at: data, withIntermediateDirectories: true)
        var options = URLResourceValues()
        options.isExcludedFromBackup = true
        try data.setResourceValues(options)
        client = try Client(directory: data.path, systemLanguage: Locale.preferredLanguages.first ?? "en")
        super.init()
        let updates = client.subscribe()
        let cache = manager.temporaryDirectory.path
        PagesKt.observe(model: model, read: { action in
            updateState(cacheDir: cache, action: action)
        }, changed: { [weak self] in self?.app.refresh() })
        DispatchQueue(label: "moe.iii.bork.updates").async { [weak self] in
            while self != nil {
                guard let change = updates.wait(timeoutMs: 1000) else { continue }
                let next = ModelKt.decodeState(snapshot: change.snapshot)
                DispatchQueue.main.sync { self?.receive(next, warning: change.warning) }
            }
        }
    }

    func open(page: Page) {
        guard page != .home else { return back() }
        app.path.append(page)
    }

    func back() {
        if !app.path.isEmpty { app.path.removeLast() }
    }

    private func receive(_ next: BorkUI.State, warning: String?) {
        let previous = model.state.room
        model.update(next: next)
        (controller.presentedViewController as? ScreenPlayer)?.updatePause()
        documents.refresh(previous)
        if let warning { model.notifyUser(code: warning) }
        guard previous?.id != model.roomId else { return }
        drafts.removeAll()
        app.invitation = nil
        app.path = NavigationPath()
        if previous != nil { audio.leave() }
        if model.inRoom { audio.enter() }
    }

    func dispatch(request: String) {
        commands.async { [self] in
            guard let error = client.execute(request: request) else { return }
            DispatchQueue.main.async { self.model.notifyUser(code: error) }
        }
    }

    func sendChat(room: String, draft: ChatDraft) {
        guard model.roomId == room, chatDraft === draft, !draft.sending else { return }
        let peer = draft.peer
        let sent = draft.text, text = draft.message, photo = draft.photo
        draft.sending = true
        commands.async { [self] in
            let error: String?
            if let photo {
                error = client.sendChatImage(room: room, peer: peer, text: text, width: photo.width,
                                             height: photo.height, data: photo.data)
            } else {
                error = client.execute(request: model.chatRequest(room: room, peer: peer, text: text))
            }
            DispatchQueue.main.async {
                guard self.model.roomId == room else { return }
                draft.sending = false
                if let error { self.model.notifyUser(code: error) }
                else {
                    if draft.text == sent { draft.text = "" }
                    draft.photo = nil
                }
            }
        }
    }

    func setAudio(_ active: Bool, capture: Bool) {
        commands.async { [self] in
            do { try client.audioSession(active: active, captureAllowed: capture) }
            catch { DispatchQueue.main.async { self.model.notifyUser(code: "audio") } }
        }
    }

    func backgroundCall(enabled: Bool) { audio.background(enabled) }
    func microphone() { audio.requestMicrophone() }

    func permissions() {
        if let settings = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(settings) }
    }

    func showInvite() {
        guard let room = model.state.room, let link = client.shareInvite() else {
            return model.notifyUser(code: "unavailable")
        }
        app.invitation = RoomInvitation(id: room.id, name: room.name, link: link,
                                        pixels: client.inviteQr(link: link))
    }

    func saveDiagnostics() {
        let version = model.version
        commands.async { [self] in
            let report = try? DiagnosticReport("Bork \(version)\n\(client.diagnostics())")
            DispatchQueue.main.async {
                if let report { self.app.report = report }
                else { self.model.notifyUser(code: "diagnosticsFailed") }
            }
        }
    }

    func sendFile(room: String, peer: String?) { documents.pickSource(room: room, peer: peer) }
    func pickFolder() { documents.pickFolder() }
    func downloadStopped(id: String) -> Bool { client.downloadStopped(transfer: id) }
    func showSavedFile(id: String) { documents.showSavedFile(id: id) }
    func watch(peer: String) {
        let player = ScreenPlayer(host: self, peer: peer)
        player.modalPresentationStyle = .fullScreen
        controller.present(player, animated: true)
    }
}

extension View {
    @ViewBuilder func glassButton(prominent: Bool = false) -> some View {
        if #available(iOS 26, *) {
            if prominent { buttonStyle(.glassProminent) }
            else { buttonStyle(.glass) }
        } else {
            if prominent { buttonStyle(.borderedProminent) }
            else { buttonStyle(.bordered) }
        }
    }
}
