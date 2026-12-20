import AVFoundation
import UIKit

private protocol ScreenRenderer: AVQueuedSampleBufferRendering {
    var status: AVQueuedSampleBufferRenderingStatus { get }
    var error: Error? { get }
}

extension AVSampleBufferDisplayLayer: ScreenRenderer {}
@available(iOS 17, *)
extension AVSampleBufferVideoRenderer: ScreenRenderer {}

private final class Display: UIView {
    override class var layerClass: AnyClass { AVSampleBufferDisplayLayer.self }
    var renderer: ScreenRenderer {
        let display = layer as! AVSampleBufferDisplayLayer
        display.videoGravity = .resizeAspect
        if #available(iOS 17, *) { return display.sampleBufferRenderer }
        return display
    }
}

final class ScreenPlayer: UIViewController {
    private unowned let host: MobileHost
    private let peer: String
    private var playback: Task<Void, Never>?
    private let pauseMessage = UILabel()

    init(host: MobileHost, peer: String) {
        self.host = host
        self.peer = peer
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { nil }

    override func loadView() {
        let display = Display()
        display.backgroundColor = .black
        let close = UIButton(type: .close)
        close.overrideUserInterfaceStyle = .dark
        close.accessibilityLabel = host.model.isChinese ? "关闭画面" : "Close screen"
        close.addAction(UIAction { [weak self] _ in self?.dismiss(animated: true) }, for: .touchUpInside)
        close.translatesAutoresizingMaskIntoConstraints = false
        display.addSubview(close)
        pauseMessage.textAlignment = .center
        pauseMessage.numberOfLines = 0
        pauseMessage.textColor = .white
        pauseMessage.backgroundColor = UIColor.black.withAlphaComponent(0.7)
        pauseMessage.translatesAutoresizingMaskIntoConstraints = false
        display.addSubview(pauseMessage)
        updatePause()
        NSLayoutConstraint.activate([
            pauseMessage.centerXAnchor.constraint(equalTo: display.centerXAnchor),
            pauseMessage.centerYAnchor.constraint(equalTo: display.centerYAnchor),
            pauseMessage.widthAnchor.constraint(equalTo: display.widthAnchor),
            pauseMessage.heightAnchor.constraint(greaterThanOrEqualToConstant: 48),
            close.topAnchor.constraint(equalTo: display.safeAreaLayoutGuide.topAnchor, constant: 8),
            close.leadingAnchor.constraint(equalTo: display.safeAreaLayoutGuide.leadingAnchor, constant: 16),
            close.widthAnchor.constraint(equalToConstant: 44), close.heightAnchor.constraint(equalToConstant: 44),
        ])
        view = display
    }

    func updatePause() {
        pauseMessage.text = host.model.screenPauseMessage(peer: peer)
        pauseMessage.isHidden = pauseMessage.text == nil
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        let renderer = (view as! Display).renderer
        let client = host.client
        playback = Task.detached(priority: .userInitiated) { [weak self, peer] in
            do {
                let stream = try client.watchVideo(peer: peer)
                var video = VideoSamples()
                while !Task.isCancelled {
                    guard let frame = try stream.nextFrame(timeoutMs: 50) else { continue }
                    try autoreleasepool {
                        if renderer.status == .failed { throw renderer.error ?? CocoaError(.fileReadCorruptFile) }
                        if !renderer.isReadyForMoreMediaData {
                            video = VideoSamples()
                            return
                        }
                        if let sample = try video.sample(frame) { renderer.enqueue(sample) }
                    }
                }
            } catch {
                if !Task.isCancelled { await self?.failed() }
            }
        }
    }

    private func failed() {
        host.model.notifyUser(code: "video")
        dismiss(animated: true)
    }

    override func viewWillDisappear(_ animated: Bool) {
        playback?.cancel()
        playback = nil
        super.viewWillDisappear(animated)
    }
}
