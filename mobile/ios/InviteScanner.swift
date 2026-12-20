import AVFoundation
import SwiftUI
import BorkUI

struct InviteScanner: View {
    private enum Stage {
        case scanning
        case unavailable
        case invalid
        case confirm(name: String, link: String)
    }

    @ObservedObject var app: BorkAppModel
    @Environment(\.dismiss) private var dismiss
    @SwiftUI.State private var stage = Stage.scanning
    @SwiftUI.State private var authorization = AVCaptureDevice.authorizationStatus(for: .video)
    @SwiftUI.State private var active = true

    var body: some View {
        NavigationStack {
            GeometryReader { area in
                ScrollView {
                    VStack(spacing: 20) {
                        content
                        Button(app.t("改用邀请链接", "Enter invite link")) { dismiss() }
                    }
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 360)
                    .padding(24)
                    .frame(maxWidth: .infinity, minHeight: area.size.height)
                }
            }
            .background(Color(uiColor: .systemGroupedBackground))
            .navigationTitle(app.t("扫码加入", "Scan QR code"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(app.t("取消", "Cancel")) { dismiss() }
                }
            }
        }
        .task {
            if authorization == .notDetermined {
                _ = await AVCaptureDevice.requestAccess(for: .video)
                authorization = AVCaptureDevice.authorizationStatus(for: .video)
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.willResignActiveNotification)) { _ in
            active = false
        }
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.didBecomeActiveNotification)) { _ in
            authorization = AVCaptureDevice.authorizationStatus(for: .video)
            active = true
        }
    }

    @ViewBuilder private var content: some View {
        switch stage {
        case .scanning:
            camera
        case .unavailable:
            status("camera.fill", app.t("相机暂时不可用", "Camera unavailable"))
            retry
        case .invalid:
            status("qrcode", app.t("无效的房间邀请", "Invalid room invite"))
            retry
        case let .confirm(name, link):
            status("person.2.fill", name)
            Text(app.t("确认房间名称后加入", "Check the room name before joining."))
                .foregroundStyle(.secondary)
            Button {
                dismiss()
                app.model.send(op: "join", value: link)
            } label: {
                Text(app.t("加入房间", "Join room")).frame(maxWidth: .infinity, minHeight: 28)
            }
            .glassButton(prominent: true).controlSize(.large)
            retry
        }
    }

    @ViewBuilder private var camera: some View {
        if !active || authorization == .notDetermined {
            ProgressView()
        } else if authorization == .authorized {
            CameraPreview { text in
                guard UIApplication.shared.applicationState == .active else { return }
                guard let text else { stage = .unavailable; return }
                guard let name = app.host.client.inviteName(link: text) else { stage = .invalid; return }
                stage = .confirm(name: name, link: text)
            }
            .aspectRatio(1, contentMode: .fit)
            .clipShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 24, style: .continuous)
                    .strokeBorder(.white.opacity(0.6), lineWidth: 2)
                    .padding(14)
            }
            Text(app.t("将 Bork 邀请二维码放入框内", "Center the Bork invite QR code in the frame."))
                .foregroundStyle(.secondary)
        } else {
            status("camera.fill", app.t("扫码需要相机权限", "Camera access is needed to scan"))
            if authorization == .denied {
                Button(app.t("打开系统设置", "Open Settings"), action: app.host.permissions)
                    .glassButton(prominent: true).controlSize(.large)
            }
        }
    }

    private func status(_ icon: String, _ title: String) -> some View {
        VStack(spacing: 18) {
            Image(systemName: icon).font(.largeTitle).foregroundStyle(.tint)
                .frame(width: 80, height: 80).background(Color.accentColor.opacity(0.12), in: Circle())
                .accessibilityHidden(true)
            Text(title).font(.title2.bold()).accessibilityAddTraits(.isHeader)
        }
    }

    private var retry: some View {
        Button(app.t("重新扫码", "Scan again")) { stage = .scanning }
            .glassButton().controlSize(.large)
    }
}

// 预览只在扫码页可见且应用处于前台时存在。转入确认、错误页或后台都会释放相机。
private struct CameraPreview: UIViewRepresentable {
    let result: (String?) -> Void

    func makeCoordinator() -> Camera { Camera(result: result) }

    func makeUIView(context: Context) -> Finder {
        let view = Finder()
        view.preview.videoGravity = .resizeAspectFill
        context.coordinator.start(view)
        return view
    }

    func updateUIView(_ view: Finder, context: Context) {}

    static func dismantleUIView(_ view: Finder, coordinator: Camera) {
        coordinator.stop()
    }
}

private final class Finder: UIView {
    override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
    var preview: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard let connection = preview.connection, connection.isVideoOrientationSupported,
              let orientation = window?.windowScene?.interfaceOrientation else { return }
        switch orientation {
        case .landscapeLeft: connection.videoOrientation = .landscapeLeft
        case .landscapeRight: connection.videoOrientation = .landscapeRight
        case .portraitUpsideDown: connection.videoOrientation = .portraitUpsideDown
        default: connection.videoOrientation = .portrait
        }
    }
}

private final class Camera: NSObject, AVCaptureMetadataOutputObjectsDelegate {
    // startRunning 和 stopRunning 都可能阻塞。重扫也要先等上一次采集停止。
    private static let queue = DispatchQueue(label: "moe.iii.bork.invite-camera")
    private let session = AVCaptureSession()
    private weak var finder: Finder?
    private var result: ((String?) -> Void)?

    init(result: @escaping (String?) -> Void) { self.result = result }

    func start(_ view: Finder) {
        view.preview.session = session
        finder = view
        let center = NotificationCenter.default
        center.addObserver(self, selector: #selector(unavailable(_:)), name: AVCaptureSession.runtimeErrorNotification,
                           object: session)
        center.addObserver(self, selector: #selector(unavailable(_:)), name: AVCaptureSession.wasInterruptedNotification,
                           object: session)
        Self.queue.async { [self] in
            guard configure() else {
                DispatchQueue.main.async { self.finish(nil) }
                return
            }
            session.startRunning()
            DispatchQueue.main.async { self.finder?.setNeedsLayout() }
        }
    }

    private func configure() -> Bool {
        guard let device = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: device),
              session.canAddInput(input) else { return false }
        session.automaticallyConfiguresApplicationAudioSession = false
        session.addInput(input)
        let output = AVCaptureMetadataOutput()
        guard session.canAddOutput(output) else { return false }
        session.addOutput(output)
        guard output.availableMetadataObjectTypes.contains(.qr) else { return false }
        output.setMetadataObjectsDelegate(self, queue: .main)
        output.metadataObjectTypes = [.qr]
        return true
    }

    func stop() {
        result = nil
        NotificationCenter.default.removeObserver(self)
        Self.queue.async { [session] in session.stopRunning() }
    }

    @objc private func unavailable(_ notification: Notification) {
        DispatchQueue.main.async { self.finish(nil) }
    }

    func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject],
                        from connection: AVCaptureConnection) {
        guard let finder else { return }
        for object in objects {
            guard let code = object as? AVMetadataMachineReadableCodeObject,
                  let box = finder.preview.transformedMetadataObject(for: code)?.bounds,
                  finder.bounds.contains(CGPoint(x: box.midX, y: box.midY)) else { continue }
            return finish(code.stringValue ?? "")
        }
    }

    // 相机可能连续多帧返回同一二维码。主线程只交付第一次结果，关闭后丢弃迟到回调。
    private func finish(_ text: String?) {
        let report = result
        result = nil
        report?(text)
    }
}
