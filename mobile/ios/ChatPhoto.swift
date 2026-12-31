import SwiftUI
import CoreTransferable
import ImageIO
import UniformTypeIdentifiers
import BorkUI

// 只在系统选择器授予访问的时间内读取原图。草稿只保存重新编码的 JPEG 和小预览。
struct ChatPhoto: Transferable {
    let data: Data
    let width: UInt16
    let height: UInt16
    let preview: CGImage
    private static let maxBytes = 512 * 1024
    private static let maxEdge = 1600
    private static let decoder = DispatchQueue(label: "moe.iii.bork.chat.photos", qos: .userInitiated)

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .image) { file in
            let url = file.file
            return try await Task.detached(priority: .userInitiated) {
                try prepare(url)
            }.value
        }
    }

    private static func prepare(_ url: URL) throws -> ChatPhoto {
        guard let size = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize, size <= 32 * 1024 * 1024,
              let source = CGImageSourceCreateWithURL(url as CFURL, nil),
              let (w, h) = dimensions(source), w <= 32768, h <= 32768, w * h <= 80_000_000,
              let preview = thumbnail(source, edge: 240) else { throw CocoaError(.fileReadCorruptFile) }
        for edge in [maxEdge, 1200, 900, 675] {
            guard let image = thumbnail(source, edge: edge),
                  let data = encode(image), data.count <= maxBytes else { continue }
            return ChatPhoto(data: data, width: UInt16(image.width), height: UInt16(image.height), preview: preview)
        }
        throw CocoaError(.fileReadTooLarge)
    }

    private static func dimensions(_ source: CGImageSource) -> (Int, Int)? {
        guard let info = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let w = info[kCGImagePropertyPixelWidth] as? Int, w > 0,
              let h = info[kCGImagePropertyPixelHeight] as? Int, h > 0 else { return nil }
        return (w, h)
    }

    private static func thumbnail(_ source: CGImageSource, edge: Int) -> CGImage? {
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: edge,
        ]
        return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
    }

    private static func encode(_ image: CGImage) -> Data? {
        let data = NSMutableData()
        guard let target = CGImageDestinationCreateWithData(data, UTType.jpeg.identifier as CFString, 1, nil) else {
            return nil
        }
        let options: [CFString: Any] = [
            kCGImageDestinationLossyCompressionQuality: 0.84,
            kCGImageDestinationBackgroundColor: CGColor(gray: 1, alpha: 1),
        ]
        CGImageDestinationAddImage(target, image, options as CFDictionary)
        return CGImageDestinationFinalize(target) ? data as Data : nil
    }

    // 快速滚动时串行解码可见图片。读取像素前检查实际类型和尺寸，避免把大图当作缩略图。
    static func load(_ client: Client, message: ChatMessage, full: Bool) async -> CGImage? {
        let id = message.id
        return await load(width: Int(message.width), height: Int(message.height), full: full) {
            client.chatImage(id: id)
        }
    }

    static func load(width: Int, height: Int, full: Bool, read: @escaping () -> Data?) async -> CGImage? {
        return await withCheckedContinuation { continuation in
            decoder.async {
                let photo = autoreleasepool { () -> CGImage? in
                    guard width <= maxEdge, height <= maxEdge,
                          let data = read(), data.count <= maxBytes,
                          let source = CGImageSourceCreateWithData(data as CFData, nil),
                          let type = CGImageSourceGetType(source), type as String == UTType.jpeg.identifier,
                          let (w, h) = dimensions(source), w == width, h == height else { return nil }
                    return thumbnail(source, edge: full ? maxEdge : 640)
                }
                continuation.resume(returning: photo)
            }
        }
    }
}

struct DraftPicture: View {
    let photo: ChatPhoto
    @SwiftUI.State private var full: CGImage?

    var body: some View {
        ZoomPhoto(image: full ?? photo.preview)
            .task {
                let data = photo.data
                full = await ChatPhoto.load(width: Int(photo.width), height: Int(photo.height), full: true) { data }
            }
    }
}

struct ChatPicture: View {
    let app: BorkAppModel
    let message: ChatMessage
    let full: Bool
    @SwiftUI.State private var image: CGImage?
    @SwiftUI.State private var failed = false

    var body: some View {
        ZStack {
            if let image {
                if full { ZoomPhoto(image: image) }
                else { Image(decorative: image, scale: 1).resizable().scaledToFill() }
            } else {
                Text(app.model.photoStatus(ready: message.ready, failed: failed))
                    .font(.footnote).foregroundStyle(full ? Color.white : Color.secondary)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: message.ready) {
            guard message.ready else { return }
            let picture = await ChatPhoto.load(app.host.client, message: message, full: full)
            guard !Task.isCancelled else { return }
            image = picture
            failed = picture == nil
        }
        .onDisappear { image = nil }
    }
}

private struct ZoomPhoto: UIViewRepresentable {
    let image: CGImage
    final class Coordinator: NSObject, UIScrollViewDelegate {
        let photo = UIImageView()
        func viewForZooming(in scrollView: UIScrollView) -> UIView? { photo }
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UIScrollView {
        let view = UIScrollView()
        view.maximumZoomScale = 5
        view.delegate = context.coordinator
        let photo = context.coordinator.photo
        photo.contentMode = .scaleAspectFit
        photo.frame = view.bounds
        photo.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(photo)
        return view
    }

    func updateUIView(_ view: UIScrollView, context: Context) {
        context.coordinator.photo.image = UIImage(cgImage: image)
    }
}
