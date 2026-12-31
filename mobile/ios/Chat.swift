import SwiftUI
import PhotosUI
import BorkUI

private enum OpenPhoto: Identifiable {
    case message(ChatMessage)
    case draft(ChatPhoto)
    var id: String {
        switch self {
        case .message(let message): return message.id
        case .draft: return "draft"
        }
    }
}

private struct ChatEnd: PreferenceKey {
    static let defaultValue = true
    static func reduce(value: inout Bool, nextValue: () -> Bool) { value = nextValue() }
}

struct ChatView: View {
    @ObservedObject var app: BorkAppModel
    let room: String
    @Environment(\.scenePhase) private var phase
    @SwiftUI.State private var atEnd = true
    @SwiftUI.State private var opened: OpenPhoto?

    var body: some View {
        let messages = app.model.chat
        VStack(spacing: 0) {
            if let latest = messages.last { history(messages, latest: latest) }
            else {
                VStack(spacing: 12) {
                    Image(systemName: "bubble.left.and.bubble.right.fill")
                        .font(.largeTitle).foregroundStyle(.tint)
                    Text(app.t("还没有消息", "No messages yet")).font(.headline)
                    note
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            if let warning = app.model.privateChatWarning {
                Text(warning).font(.footnote).foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 18).padding(.top, 6)
            }
            ChatInput(app: app, room: room, draft: app.host.chatDraft) { opened = .draft($0) }
        }
        .frame(maxWidth: 740)
        .frame(maxWidth: .infinity)
        .background(Color(uiColor: .systemGroupedBackground))
        .toolbar {
            ToolbarItem(placement: .principal) { ChatSelector(app: app) }
            ToolbarItem(placement: .navigationBarTrailing) {
                Menu { CallActions(app: app) } label: {
                    Label(app.t("通话操作", "Call controls"), systemImage: app.state.muted ? "mic.slash.fill" : "phone.fill")
                }
            }
        }
        .fullScreenCover(item: $opened) { photo in
            ZStack(alignment: .topTrailing) {
                Color.black.ignoresSafeArea()
                switch photo {
                case .message(let message): ChatPicture(app: app, message: message, full: true)
                case .draft(let draft): DraftPicture(photo: draft)
                }
                Button { opened = nil } label: {
                    Image(systemName: "xmark.circle.fill").font(.title).symbolRenderingMode(.palette)
                        .foregroundStyle(.white, .black.opacity(0.55)).frame(width: 48, height: 48)
                }
                .padding(8).accessibilityLabel(app.t("关闭", "Close"))
            }
        }
    }

    private var note: some View {
        Text(app.model.chatNote).font(.footnote).foregroundStyle(.secondary)
            .multilineTextAlignment(.center).frame(maxWidth: 340).padding(.horizontal, 16)
    }

    private func read(_ message: ChatMessage) {
        if phase == .active && opened == nil { app.model.readChat(id: message.id) }
    }

    private func history(_ messages: [ChatMessage], latest: ChatMessage) -> some View {
        GeometryReader { area in
            ScrollViewReader { scroll in
                ScrollView {
                    LazyVStack(spacing: 6) {
                        if app.model.chatPeer == nil { note.padding(.vertical, 10) }
                        ForEach(Array(messages.enumerated()), id: \.element.id) { index, message in
                            let first = message.startsGroup(previous: index == 0 ? nil : messages[index - 1])
                            ChatBubble(app: app, message: message, mine: message.author == room, first: first) {
                                opened = .message(message)
                            }
                        }
                        Color.clear.frame(height: 2).id("end")
                    }
                    .padding(.horizontal, 14)
                    .frame(minHeight: area.size.height, alignment: .bottom)
                    .background(GeometryReader { list in
                        Color.clear.preference(key: ChatEnd.self,
                            value: list.frame(in: .named("chat")).maxY <= area.size.height + 12)
                    })
                }
                .coordinateSpace(name: "chat")
                .scrollDismissesKeyboard(.interactively)
                .onAppear {
                    guard atEnd else { return }
                    scroll.scrollTo("end", anchor: .bottom)
                    read(latest)
                }
                .onPreferenceChange(ChatEnd.self) { bottom in
                    atEnd = bottom
                    if bottom { read(latest) }
                }
                // 浏览旧消息时不抢走滚动位置。发一条自己的消息会回到末尾。
                .onChange(of: latest.id) { _ in
                    if atEnd || latest.author == room {
                        scroll.scrollTo("end", anchor: .bottom)
                        read(latest)
                    }
                }
                .onChange(of: area.size.height) { _ in
                    if atEnd { scroll.scrollTo("end", anchor: .bottom) }
                }
                .onChange(of: phase) { _ in if atEnd { read(latest) } }
                .onChange(of: opened?.id) { _ in if atEnd { read(latest) } }
                .overlay(alignment: .bottomTrailing) {
                    if !atEnd {
                        Button { withAnimation { scroll.scrollTo("end", anchor: .bottom) } } label: {
                            Image(systemName: "arrow.down").font(.headline).frame(width: 44, height: 44)
                                .background(.regularMaterial, in: Circle())
                                .overlay(alignment: .topTrailing) {
                                    if app.model.unread(peer: app.model.chatPeer) { Circle().fill(.tint).frame(width: 10, height: 10) }
                                }
                        }
                        .accessibilityLabel(app.t("最新消息", "Latest messages")).padding(12)
                    }
                }
            }
        }
    }
}

private struct ChatSelector: View {
    @ObservedObject var app: BorkAppModel

    var body: some View {
        let roomLabel = app.t("房间聊天", "Room chat")
        let privateLabel = app.t("私聊", "Private chat")
        let peers = app.model.chatPeers
        Menu {
            choice(nil, name: Text(verbatim: roomLabel))
            Section(privateLabel) {
                if peers.isEmpty { Text(app.t("暂无可私聊的成员", "No one available for private chat")) }
                ForEach(peers, id: \.self) { id in
                    choice(id, name: app.model.privateName(id: id).styled)
                }
            }
        } label: {
            VStack(spacing: 0) {
                HStack(spacing: 4) {
                    Text(app.model.chatPeer == nil ? roomLabel : privateLabel)
                    Image(systemName: "chevron.down").fontWeight(.semibold)
                    if app.model.unreadElsewhere {
                        Circle().fill(.tint).frame(width: 8, height: 8)
                            .accessibilityLabel(app.t("有新消息", "New messages"))
                    }
                }
                .font(.caption2)
                HStack(spacing: 0) {
                    Text(app.model.chatTitle).font(.headline).foregroundStyle(.primary)
                    if let tag = app.model.chatTag {
                        Text(tag).font(.caption2).foregroundStyle(.secondary).layoutPriority(1)
                    }
                }
            }
            .lineLimit(1).frame(minHeight: 44)
        }
    }

    private func choice(_ peer: String?, name: Text) -> some View {
        Button { app.model.selectChat(peer: peer) } label: {
            name
            if let peer, app.model.leftRoom(id: peer) { Text(app.t("已离开", "Left")) }
            if app.model.unread(peer: peer) {
                Image(systemName: "circle.fill").accessibilityLabel(app.t("有新消息", "New messages"))
            } else if peer == app.model.chatPeer {
                Image(systemName: "checkmark")
            }
        }
    }
}

private struct BubbleShape: Shape {
    let mine: Bool

    func path(in rect: CGRect) -> Path {
        let corners: UIRectCorner = [.topLeft, .topRight, mine ? .bottomLeft : .bottomRight]
        return Path(UIBezierPath(roundedRect: rect, byRoundingCorners: corners,
                                 cornerRadii: CGSize(width: 18, height: 18)).cgPath)
    }
}

private struct ChatBubble: View {
    let app: BorkAppModel
    let message: ChatMessage
    let mine: Bool
    let first: Bool
    let open: () -> Void

    var body: some View {
        let file = app.model.chatFile(message: message)
        let gap: CGFloat = file == nil ? 42 : 10
        HStack(spacing: 0) {
            if mine { Spacer(minLength: gap) }
            Group {
                if let file {
                    FileSummary(app: app, file: file, time: time, sender: sender)
                } else {
                    // 姓名和图片跨两列。右列只放时间，短文字也不会把时间挤到中间。
                    Grid(alignment: .leading, horizontalSpacing: 0, verticalSpacing: 4) {
                        sender
                        if message.hasPhoto { photo }
                        if !message.text.isEmpty {
                            GridRow(alignment: .bottom) {
                                Text(verbatim: message.text).textSelection(.enabled)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .padding(.horizontal, 9).padding(.vertical, 4)
                                time.fixedSize().foregroundStyle(.secondary).padding(.trailing, 9)
                                    .padding(.bottom, 4).gridColumnAlignment(.trailing)
                            }
                        }
                    }
                    .padding(4)
                }
            }
            .frame(maxWidth: message.hasPhoto ? 308 : nil)
            .background(mine ? Color.accentColor.opacity(0.15) : Color.clear)
            .background(Color(uiColor: .secondarySystemGroupedBackground))
            .clipShape(BubbleShape(mine: mine))
            .clipShape(RoundedRectangle(cornerRadius: 5))
            .frame(maxWidth: file != nil ? 308 : nil, alignment: mine ? .trailing : .leading)
            if !mine { Spacer(minLength: gap) }
        }
    }

    @ViewBuilder private var sender: some View {
        if !mine && first && message.peer == nil {
            app.model.senderName(message: message).styled.font(.subheadline.weight(.semibold)).lineLimit(1)
                .foregroundStyle(.tint).padding(.horizontal, 9).padding(.top, 3)
        }
    }

    private var time: Text {
        Text(Date(timeIntervalSince1970: Double(message.sentAt) / 1000), style: .time)
            .font(.caption2.monospacedDigit())
    }

    private var photo: some View {
        let ratio = min(2.2, max(0.72, CGFloat(message.width) / CGFloat(message.height)))
        return Button(action: open) {
            Color(uiColor: .tertiarySystemFill).aspectRatio(ratio, contentMode: .fit)
                .overlay { ChatPicture(app: app, message: message, full: false) }
                .clipShape(RoundedRectangle(cornerRadius: 14))
                .overlay(alignment: .bottomTrailing) {
                    if message.text.isEmpty {
                        time.foregroundStyle(.white).padding(.horizontal, 7).padding(.vertical, 3)
                            .background(.black.opacity(0.58), in: Capsule()).padding(6)
                    }
                }
        }
        .buttonStyle(.plain).disabled(!message.ready).accessibilityLabel(app.t("查看图片", "View photo"))
    }
}

// 草稿绑定原对话，切换对话后返回的图片和发送结果只更新原稿。
final class ChatDraft: ObservableObject {
    let peer: String?
    @Published var text = ""
    @Published var photo: ChatPhoto?
    @Published var sending = false
    var message: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

    init(peer: String?) { self.peer = peer }
}

private struct ChatInput: View {
    @ObservedObject var app: BorkAppModel
    let room: String
    @ObservedObject var draft: ChatDraft
    let preview: (ChatPhoto) -> Void
    @SwiftUI.State private var selection: PhotosPickerItem?
    @Environment(\.verticalSizeClass) private var height

    private var busy: Bool { selection != nil || draft.sending }
    private var compact: Bool { height == .compact }

    private func attachment(_ photo: ChatPhoto) -> some View {
        HStack(spacing: 0) {
            Button { preview(photo) } label: {
                Image(decorative: photo.preview, scale: 1).resizable().scaledToFit()
                    .frame(maxWidth: 52, maxHeight: 38).clipShape(RoundedRectangle(cornerRadius: 6))
                    .frame(width: 52, height: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityLabel(app.t("预览待发送图片", "Preview photo"))
            Button { draft.photo = nil } label: {
                Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
                    .font(.title3).frame(width: 44, height: 44)
            }
            .accessibilityLabel(app.t("移除图片", "Remove photo")).disabled(busy)
        }
    }

    var body: some View {
        let remaining = app.model.chatRemaining(text: draft.text)
        HStack(alignment: .bottom, spacing: 8) {
            HStack(spacing: 4) {
                if let photo = draft.photo {
                    attachment(photo).padding(.leading, 9)
                } else {
                    ChatAttachments(app: app, selection: $selection).disabled(busy || app.model.privateChatWarning != nil)
                }
                TextField(draft.photo == nil ? app.t("输入消息", "Message") : app.t("添加说明", "Add a caption"),
                          text: $draft.text, axis: .vertical)
                    .textFieldStyle(.plain).lineLimit(1...(compact ? 2 : 5))
                    .padding(.vertical, 8).frame(minHeight: 44, alignment: .leading)
                if remaining <= 100 {
                    Text(String(remaining)).font(.caption.monospacedDigit())
                        .foregroundStyle(remaining < 0 ? Color.red : Color.secondary)
                }
            }
            .padding(.trailing, 12)
            .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 22))
            Button { app.host.sendChat(room: room, draft: draft) } label: {
                ZStack {
                    if busy { ProgressView() }
                    else { Image(systemName: "arrow.up").font(.title3.weight(.bold)) }
                }
                .frame(width: 32, height: 32)
            }
            .glassButton(prominent: true).buttonBorderShape(.capsule)
            .disabled(busy || app.model.privateChatWarning != nil || remaining < 0 || (draft.message.isEmpty && draft.photo == nil))
            .accessibilityLabel(app.t("发送", "Send"))
        }
        .padding(.horizontal, 14).padding(.vertical, 8)
        .task(id: selection) {
            guard let selection else { return }
            let prepared = try? await selection.loadTransferable(type: ChatPhoto.self)
            guard !Task.isCancelled, app.model.roomId == room else { return }
            self.selection = nil
            if let prepared { draft.photo = prepared }
            else { app.model.notifyUser(code: "chatPhoto") }
        }
    }
}
