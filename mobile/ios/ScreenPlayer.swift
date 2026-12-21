import AVFoundation
import UIKit
import VideoToolbox

private protocol ScreenRenderer: AVQueuedSampleBufferRendering {
    var status: AVQueuedSampleBufferRenderingStatus { get }
    var error: Error? { get }
    var requiresFlushToResumeDecoding: Bool { get }
}

extension AVSampleBufferDisplayLayer: ScreenRenderer {}
@available(iOS 17, *)
extension AVSampleBufferVideoRenderer: ScreenRenderer {}

private struct Playback {
    private var video = VideoSamples()
    private var software = false
    private var generation: UInt32?

    mutating func enqueue(_ frame: Frame, on renderer: ScreenRenderer, stream: VideoStream) throws {
        do {
            try prepare(frame, on: renderer, stream: stream)
            guard renderer.isReadyForMoreMediaData else {
                video = VideoSamples()
                return
            }
            let starting = video.waitingForKey
            guard let sample = try video.sample(frame, software: software) else { return }
            renderer.enqueue(sample)
            if starting {
                let backend: DecoderEvent = frame.codec == .h264 ? .system : .hardware
                stream.decoderEvent(event: software ? .software : backend, generation: frame.generation)
            }
        } catch {
            stream.decoderEvent(event: .failed, generation: frame.generation)
            if frame.codec == .h264 { throw error }
            video = VideoSamples()
            renderer.flush()
        }
    }

    private mutating func prepare(_ frame: Frame, on renderer: ScreenRenderer, stream: VideoStream) throws {
        if generation != frame.generation {
            if generation != nil { renderer.flush() }
            generation = frame.generation
            video = VideoSamples()
            software = false
            return
        }
        guard renderer.status == .failed else { return }
        // 系统暂时收回解码资源时，清空队列后从关键帧恢复即可。
        if frame.codec == .h264 && !renderer.requiresFlushToResumeDecoding {
            guard #available(iOS 17, *), !software else {
                throw renderer.error ?? CocoaError(.fileReadCorruptFile)
            }
            software = true
        }
        renderer.flush()
        video = VideoSamples()
        stream.decoderEvent(event: .retry, generation: frame.generation)
    }
}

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
                let av1: Bool
                if #available(iOS 17, *) {
                    av1 = VTIsHardwareDecodeSupported(kCMVideoCodecType_AV1)
                } else {
                    av1 = false
                }
                stream.setCodecs(hevc: VTIsHardwareDecodeSupported(kCMVideoCodecType_HEVC), av1: av1)
                var video = Playback()
                while !Task.isCancelled {
                    guard let frame = try stream.nextFrame(timeoutMs: 50) else { continue }
                    try autoreleasepool {
                        try video.enqueue(frame, on: renderer, stream: stream)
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
