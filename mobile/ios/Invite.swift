import SwiftUI
import BorkUI

// 仅在用户打开邀请面板时取出链接。二维码和分享操作使用同一份邀请。
struct RoomInvitation: Identifiable {
    let id: String
    let name: String
    let link: String
    let code: CGImage?

    init(id: String, name: String, link: String, pixels: Data) {
        self.id = id
        self.name = name
        self.link = link
        let side = Int(Double(pixels.count).squareRoot())
        guard side > 0, let provider = CGDataProvider(data: pixels as CFData) else {
            code = nil
            return
        }
        code = CGImage(width: side, height: side, bitsPerComponent: 8, bitsPerPixel: 8,
                       bytesPerRow: side, space: CGColorSpaceCreateDeviceGray(),
                       bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.none.rawValue),
                       provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    }
}

struct InviteSheet: View {
    @ObservedObject var app: BorkAppModel
    let invitation: RoomInvitation
    @Environment(\.displayScale) private var scale
    @Environment(\.colorScheme) private var scheme
    @Environment(\.dismiss) private var dismiss
    @SwiftUI.State private var copied = false

    var body: some View {
        NavigationStack {
            GeometryReader { area in
                ScrollView {
                    VStack(spacing: 20) {
                        Text(invitation.name)
                            .font(.title2.bold()).accessibilityAddTraits(.isHeader)
                        if let code = invitation.code {
                            qrImage(code)
                            Text(app.t("用 Bork 扫码加入", "Scan with Bork to join"))
                                .font(.subheadline).foregroundStyle(.secondary)
                        } else {
                            Text(app.t("二维码不可用，请分享邀请链接。",
                                       "QR code unavailable. Share the invite link instead."))
                                .foregroundStyle(.secondary)
                        }
                        actions
                        Label(app.t("请只分享给信任的人", "Only share with people you trust"),
                              systemImage: "lock")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 360)
                    .padding(24)
                    .frame(maxWidth: .infinity, minHeight: area.size.height)
                }
            }
            .background(Color(uiColor: .systemGroupedBackground))
            .navigationTitle(app.t("房间邀请", "Room invite"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(app.t("完成", "Done")) { dismiss() }
                }
            }
        }
        .presentationDragIndicator(.visible)
    }

    private func qrImage(_ code: CGImage) -> some View {
        let ink = scheme == .dark ? Color(red: 20 / 255, green: 29 / 255, blue: 54 / 255) : .black
        let paper = scheme == .dark ? Color(red: 151 / 255, green: 168 / 255, blue: 207 / 255) : .white
        return GeometryReader { area in
            // 每格占整数个物理像素。网格的白色部分显示底色，黑色部分透出码点。
            let cells = CGFloat(code.width)
            let side = floor(area.size.width * scale / cells) * cells / scale
            paper.mask {
                Image(decorative: code, scale: 1)
                    .interpolation(.none).resizable().luminanceToAlpha()
            }
            .background(ink)
            .frame(width: side, height: side)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .aspectRatio(1, contentMode: .fit).frame(maxWidth: 252)
        .padding(10)
        .background(paper, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .shadow(color: .black.opacity(0.07), radius: 12, y: 4)
        .privacySensitive()
    }

    private var actions: some View {
        VStack(spacing: 12) {
            Button {
                UIPasteboard.general.string = invitation.link
                copied = true
                UIAccessibility.post(notification: .announcement, argument: app.t("链接已复制", "Link copied"))
            } label: {
                Label(copied ? app.t("链接已复制", "Link copied") : app.t("复制邀请链接", "Copy invite link"),
                      systemImage: copied ? "checkmark" : "doc.on.doc")
                    .frame(maxWidth: .infinity, minHeight: 28)
            }
            .glassButton(prominent: true)
            .task(id: copied) {
                guard copied else { return }
                do { try await Task.sleep(for: .seconds(2)) } catch { return }
                copied = false
            }
            ShareLink(item: invitation.link) {
                Label(app.t("分享邀请", "Share invite"), systemImage: "square.and.arrow.up")
                    .frame(maxWidth: .infinity, minHeight: 28)
            }
            .glassButton()
        }
        .font(.body)
        .controlSize(.large)
        .buttonBorderShape(.capsule)
    }
}
