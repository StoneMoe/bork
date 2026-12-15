import UIKit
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
            window.rootViewController = host.navigation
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
        host?.model.systemLanguage(value: Locale.preferredLanguages.first ?? "en")
        host?.audio.resume()
    }

    func sceneDidEnterBackground(_ scene: UIScene) {
        host?.audio.pause()
    }
}

final class MobileHost: NSObject, Host, UIGestureRecognizerDelegate {
    let client: Client
    let navigation = UINavigationController()
    private let commands = DispatchQueue(label: "moe.iii.bork.commands")
    lazy var model = Model(host: self, snapshot: client.snapshot(),
                           version: Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "")
    lazy var audio = CallAudio(host: self)
    private lazy var documents = Documents(host: self)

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
        navigation.setNavigationBarHidden(true, animated: false)
        navigation.setViewControllers([PagesKt.makePage(model: model, page: .home)], animated: false)
        navigation.interactivePopGestureRecognizer?.delegate = self
        DispatchQueue(label: "moe.iii.bork.updates").async { [weak self] in
            while self != nil {
                guard let change = updates.wait(timeoutMs: 1000) else { continue }
                DispatchQueue.main.sync { self?.receive(change) }
            }
        }
    }

    func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
        navigation.viewControllers.count > 1 && navigation.transitionCoordinator == nil
    }

    func open(page: Page) {
        guard page != .home else { return back() }
        let controller = PagesKt.makePage(model: model, page: page)
        navigation.pushViewController(controller, animated: true)
    }

    func back() { navigation.popViewController(animated: true) }

    private func receive(_ change: Change) {
        let previous = model.inRoom
        model.update(snapshot: change.snapshot)
        documents.refresh()
        if let warning = change.warning { model.notifyUser(code: warning) }
        guard previous != model.inRoom else { return }
        navigation.popToRootViewController(animated: false)
        if model.inRoom { audio.enter() } else { audio.leave() }
    }

    func dispatch(request: String) {
        commands.async { [self] in
            guard let error = client.execute(request: request) else { return }
            DispatchQueue.main.async { self.model.notifyUser(code: error) }
        }
    }

    func setAudio(_ active: Bool, capture: Bool) {
        commands.async { [self] in
            do { try client.audioSession(active: active, captureAllowed: capture) }
            catch { DispatchQueue.main.async { self.model.notifyUser(code: "audio") } }
        }
    }

    func microphone() { audio.requestMicrophone() }

    func permissions() {
        if let settings = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(settings) }
    }

    func share() {
        guard let link = client.shareInvite() else { return }
        let panel = UIActivityViewController(activityItems: [link], applicationActivities: nil)
        if let popover = panel.popoverPresentationController {
            popover.sourceView = navigation.view
            let bounds = navigation.view.bounds.inset(by: navigation.view.safeAreaInsets)
            popover.sourceRect = CGRect(x: bounds.maxX - 125, y: bounds.minY + 12, width: 40, height: 40)
        }
        navigation.present(panel, animated: true)
    }

    func doCopyDiagnostics() {
        commands.async { [self] in
            let report = try? client.diagnostics()
            DispatchQueue.main.async {
                if let report {
                    UIPasteboard.general.setItems([["public.utf8-plain-text": report]], options: [.localOnly: true])
                    self.model.notifyUser(code: "copied")
                } else { self.model.notifyUser(code: "unavailable") }
            }
        }
    }

    func sendFile(peer: String) { documents.pickSource(peer) }
    func saveFile(transfer: String, name: String) { documents.pickFolder(transfer, name: name) }
    func watch(peer: String) {
        let player = ScreenPlayer(host: self, peer: peer)
        player.modalPresentationStyle = .fullScreen
        navigation.present(player, animated: true)
    }
}
