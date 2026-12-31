import SwiftUI
import UniformTypeIdentifiers
import BorkUI

// 房间和更新状态由共享模型持有。导航路径和短时提示属于当前 iOS 界面。
final class BorkAppModel: ObservableObject {
    unowned let host: MobileHost
    var model: Model { host.model }
    var state: BorkUI.State { model.state }
    @Published var path = NavigationPath()
    @Published var invitation: RoomInvitation?
    @Published var showingUpdate = false
    @Published var notice: String?
    @Published var report: DiagnosticReport?

    init(host: MobileHost) { self.host = host }

    func t(_ zh: String, _ en: String) -> String { state.t(zh: zh, en: en) }
    func message(_ code: String) -> String { model.message(code: code) }

    func refresh() {
        objectWillChange.send()
        if let code = model.takeNotice() { notice = message(code) }
    }

    var theme: ColorScheme? {
        switch state.theme {
        case "light": return .light
        case "dark": return .dark
        default: return nil
        }
    }
}

struct BorkRoot: View {
    @ObservedObject var app: BorkAppModel

    var body: some View {
        NavigationStack(path: $app.path) {
            home
                .toolbar { toolbar }
                .navigationDestination(for: Page.self) { page in
                    if page == .settings {
                        SettingsView(app: app)
                            .navigationTitle(app.t("设置", "Settings"))
                            .navigationBarTitleDisplayMode(.inline)
                    } else if page == .chat, let room = app.model.roomId {
                        ChatView(app: app, room: room)
                            .id(room + (app.model.chatPeer ?? ""))
                            .navigationBarTitleDisplayMode(.inline)
                    }
                }
                .navigationDestination(for: Entry.self) { entry in
                    EntryView(app: app, entry: entry)
                }
        }
        .overlay(alignment: .top) { notice }
        .fileExporter(isPresented: exportingReport, document: app.report, contentType: .plainText,
                      defaultFilename: "Bork-diagnostics.txt") { result in
            switch result {
            case .success: app.model.notifyUser(code: "saved")
            case .failure: app.model.notifyUser(code: "diagnosticsFailed")
            }
        }
        .sheet(item: $app.invitation) { invitation in
            InviteSheet(app: app, invitation: invitation)
        }
        .sheet(isPresented: $app.showingUpdate) {
            VersionSheet(app: app)
        }
        .preferredColorScheme(app.theme)
        .environment(\.locale, Locale(identifier: app.model.isChinese ? "zh-Hans" : "en"))
    }

    private var exportingReport: Binding<Bool> {
        // 取消导出时系统只重置绑定，不调用完成回调。
        Binding(get: { app.report != nil }, set: { if !$0 { app.report = nil } })
    }

    @ViewBuilder private var home: some View {
        if let room = app.state.room {
            RoomView(app: app, room: room, draft: app.host.chatDraft)
                .navigationTitle(room.name).navigationBarTitleDisplayMode(.inline)
        } else if #available(iOS 17, *) {
            LobbyView(app: app)
                .navigationTitle("Bork").toolbarTitleDisplayMode(.inlineLarge)
        } else {
            LobbyView(app: app)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .navigationBarLeading) {
                        Text("Bork").font(.title2.bold()).accessibilityAddTraits(.isHeader)
                    }
                }
        }
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        if app.state.room != nil {
            ToolbarItem(placement: .navigationBarLeading) {
                Button(action: app.host.showInvite) {
                    Label(app.t("分享房间邀请", "Share room invite"), systemImage: "square.and.arrow.up")
                }
            }
        }
        ToolbarItemGroup(placement: .navigationBarTrailing) {
            if app.model.showTunnelWarning {
                TunnelWarning(app: app)
            }
            if let action = app.model.updateAction {
                if let info = app.model.updateInfo {
                    Button {
                        app.model.checkUpdate()
                        app.showingUpdate = true
                    } label: {
                        Label(action, systemImage: info.hasUpdate ? "arrow.up.circle.fill" : "arrow.up.circle")
                    }
                    .tint(.blue)
                } else {
                    Menu { UpdateWebsiteLink(model: app.model) } label: {
                        Label(action, systemImage: "arrow.up.circle")
                    }
                    .tint(.blue)
                }
            }
            Button { app.host.open(page: .settings) } label: {
                Label(app.t("设置", "Settings"), systemImage: "gearshape")
            }
        }
    }

    @ViewBuilder private var notice: some View {
        if let message = app.notice {
            Text(message).font(.callout).multilineTextAlignment(.center)
                .padding(.horizontal, 18).padding(.vertical, 12)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 22))
                .padding().allowsHitTesting(false)
                .task(id: message) {
                    UIAccessibility.post(notification: .announcement, argument: message)
                    do { try await Task.sleep(for: .seconds(3)) } catch { return }
                    app.notice = nil
                }
        }
    }
}

private struct TunnelWarning: View {
    @ObservedObject var app: BorkAppModel
    @SwiftUI.State private var open = false

    var body: some View {
        Button { open = true } label: {
            Label(app.model.tunnelTitle, systemImage: "exclamationmark.triangle.fill")
        }
        .tint(.orange)
        .alert(app.model.tunnelTitle, isPresented: $open) {
            Button(app.t("忽略此条", "Dismiss")) { app.model.dismissTunnelWarning() }
            Button(app.t("关闭", "Close"), role: .cancel) {}
        } message: {
            Text(app.model.tunnelDetail)
        }
    }
}

private enum Entry: Hashable { case create, join }

private struct LobbyView: View {
    @ObservedObject var app: BorkAppModel

    var body: some View {
        GeometryReader { area in
            ScrollView {
                VStack(spacing: 16) {
                    Button { app.path.append(Entry.create) } label: {
                        Label(app.t("创建房间", "Create room"), systemImage: "plus")
                            .frame(maxWidth: .infinity, minHeight: 30)
                    }
                    .glassButton(prominent: true)
                    Button { app.path.append(Entry.join) } label: {
                        Label(app.t("加入房间", "Join room"), systemImage: "arrow.right.to.line")
                            .frame(maxWidth: .infinity, minHeight: 30)
                    }
                    .glassButton()
                    if !app.state.recent.isEmpty { recent.padding(.top, 16) }
                }
                .font(.headline)
                .controlSize(.large)
                .buttonBorderShape(.capsule)
                .frame(maxWidth: 420)
                .padding(24)
                .frame(maxWidth: .infinity, minHeight: area.size.height * 0.88)
            }
        }
        .background(Color(uiColor: .systemGroupedBackground))
    }

    private var recent: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(app.t("最近房间", "Recent rooms"))
                .font(.subheadline.weight(.semibold)).foregroundStyle(.secondary)
                .padding(.bottom, 8)
            ForEach(app.state.recent, id: \.id) { item in
                HStack {
                    Button { app.model.send(op: "rejoin", value: item.id) } label: {
                        Text(item.name).lineLimit(1)
                            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                            .contentShape(Rectangle())
                    }
                    Button { app.model.send(op: "forget", value: item.id) } label: {
                        Image(systemName: "xmark.circle.fill")
                            .foregroundStyle(.secondary).frame(width: 44, height: 44)
                    }
                    .accessibilityLabel(app.t("移除 ", "Remove ") + item.name)
                }
                .buttonStyle(.plain).font(.body)
                if item.id != app.state.recent.last?.id { Divider() }
            }
        }
    }
}

private struct EntryView: View {
    @ObservedObject var app: BorkAppModel
    let entry: Entry
    @SwiftUI.State private var draft = ""
    @SwiftUI.State private var scanning = false
    @FocusState private var focused: Bool

    var body: some View {
        let title = entry == .create ? app.t("创建房间", "Create room") : app.t("加入房间", "Join room")
        Form {
            if entry == .join {
                Button {
                    focused = false
                    scanning = true
                } label: {
                    Label(app.t("扫码加入", "Scan QR code"), systemImage: "qrcode.viewfinder")
                        .frame(maxWidth: .infinity, minHeight: 30)
                }
                .glassButton().controlSize(.large)
                .listRowInsets(EdgeInsets()).listRowBackground(Color.clear)
            }
            Section(entry == .create ? app.t("房间名称", "Room name") : app.t("邀请链接", "Invite link")) {
                TextField(entry == .create ? app.t("输入房间名称", "Enter a room name") : "bork://join/…",
                          text: $draft, axis: entry == .create ? .horizontal : .vertical)
                    .lineLimit(1...5).focused($focused).autocorrectionDisabled()
                    .textInputAutocapitalization(.never).submitLabel(.done).onSubmit(submit)
            }
            Button(action: submit) { Text(title).frame(maxWidth: .infinity) }
                .controlSize(.large).glassButton(prominent: true)
                .disabled(empty).listRowInsets(EdgeInsets()).listRowBackground(Color.clear)
        }
        .navigationTitle(title).navigationBarTitleDisplayMode(.inline)
        .onAppear { focused = entry == .create }
        .sheet(isPresented: $scanning) {
            InviteScanner(app: app)
        }
    }

    private var empty: Bool { draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    private func submit() {
        if !empty { app.model.send(op: entry == .create ? "create" : "join", value: draft) }
    }
}
