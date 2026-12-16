import SwiftUI
import BorkUI

private extension BorkUI.Member {
    var displayName: String { nickname.isEmpty ? String(id.prefix(8)) : nickname }
}

struct RoomView: View {
    @ObservedObject var app: BorkAppModel
    let room: BorkUI.Room

    var body: some View {
        List {
            Section { transfers }
            Section {
                member(nil)
                ForEach(room.members, id: \.id) { peer in member(peer) }
                if room.members.isEmpty {
                    Button(action: app.host.share) {
                        Label(app.t("邀请朋友加入", "Invite friends"), systemImage: "person.badge.plus")
                    }
                }
            } header: {
                Text(app.t("房间成员", "Members") + " · \(room.members.count + 1)").textCase(nil)
            }
            notices
        }
        .safeAreaInset(edge: .bottom) { controls.padding(.vertical, 12) }
    }

    private var transfers: some View {
        let pending = room.files.lazy.filter(\.incoming).count
        return NavigationLink(value: Page.files) {
            Label {
                VStack(alignment: .leading, spacing: 4) {
                    LabeledContent(app.t("文件传输", "File transfers")) {
                        if pending > 0 {
                            Text(app.t("\(pending) 个待接收", "\(pending) pending"))
                                .font(.subheadline.weight(.medium)).foregroundStyle(.tint)
                        }
                    }
                    if app.model.hasSaveFailure {
                        Text(app.t("保存失败，请重新选择目录", "Save failed. Choose another folder."))
                            .font(.subheadline).foregroundStyle(.secondary)
                    }
                }
            } icon: {
                Image(systemName: pending > 0 ? "tray.and.arrow.down.fill" : "tray")
            }
        }
    }

    @ViewBuilder private var notices: some View {
        if app.model.denied {
            Button(app.t("麦克风未授权，打开系统设置", "Microphone access denied. Open settings"),
                   action: app.host.permissions)
        }
        if let issue = app.state.issue {
            Button(app.message(issue)) { app.host.open(page: .settings) }
        }
    }

    private func member(_ peer: BorkUI.Member?) -> some View {
        let speaking = peer?.speaking ?? app.state.audio.speaking
        let nickname = app.state.nickname
        let name = peer?.displayName ?? (nickname.isEmpty ? app.t("我", "Me") : nickname)
        return HStack(spacing: 10) {
            Image(systemName: speaking ? "waveform" : "person.fill")
                .foregroundStyle(speaking ? Color.green : Color.secondary)
                .frame(width: 24)
                .accessibilityLabel(app.t("正在发言", "Speaking"))
                .accessibilityHidden(!speaking)
            VStack(alignment: .leading, spacing: 4) {
                Text(name).lineLimit(2)
                HStack(spacing: 6) {
                    Text(connection(peer))
                    if peer?.muted ?? app.state.muted {
                        Image(systemName: "mic.slash.fill")
                            .accessibilityLabel(app.t("麦克风已静音", "Microphone muted"))
                    }
                    if peer?.playbackMuted ?? app.state.playbackMuted {
                        Image(systemName: "speaker.slash.fill")
                            .accessibilityLabel(app.t("扬声器已静音", "Sound muted"))
                    }
                }
                .font(.subheadline).foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if let peer {
                memberActions(peer)
            }
        }
        .padding(.vertical, 4)
    }

    private func connection(_ peer: BorkUI.Member?) -> String {
        guard let peer else { return app.t("本机", "You") }
        let route = peer.direct ? app.t("直连", "Direct") : app.t("经其他成员转发", "Via a peer")
        guard let latency = peer.latency else { return route }
        return "\(route) · \(latency.int64Value) ms"
    }

    private func memberActions(_ peer: BorkUI.Member) -> some View {
        HStack(spacing: 0) {
            if peer.screen != nil {
                Button { app.host.watch(peer: peer.id) } label: {
                    Label(app.t("观看共享", "Watch screen"), systemImage: "play.rectangle")
                        .frame(width: 44, height: 44)
                }
            }
            Button { app.host.sendFile(peer: peer.id) } label: {
                Label(app.t("发送文件给 ", "Send file to ") + peer.displayName, systemImage: "paperclip")
                    .frame(width: 44, height: 44)
            }
        }
        .labelStyle(.iconOnly)
        .buttonStyle(.borderless)
    }

    private var controls: some View {
        let muted = app.state.muted
        let silent = app.state.playbackMuted
        return HStack(spacing: 18) {
            Button {
                if muted { app.host.microphone() } else { app.model.set(op: "mute", value: true) }
            } label: {
                Label(muted ? app.t("开启麦克风", "Unmute") : app.t("关闭麦克风", "Mute"),
                      systemImage: muted ? "mic.slash.fill" : "mic.fill")
            }
            .glassButton().tint(muted ? .red : .primary)
            Button { app.model.set(op: "playbackMute", value: !silent) } label: {
                Label(silent ? app.t("开启扬声器", "Enable sound") : app.t("静音扬声器", "Mute sound"),
                      systemImage: silent ? "speaker.slash.fill" : "speaker.wave.2.fill")
            }
            .glassButton().tint(silent ? .red : .primary)
            Button(action: app.model.leave) {
                Label(app.t("离开房间", "Leave room"), systemImage: "phone.down.fill")
            }
            .glassButton(prominent: true).tint(.red)
        }
        .buttonBorderShape(.capsule)
        .labelStyle(.iconOnly)
        .font(.title2)
        .controlSize(.large)
    }
}

struct TransfersView: View {
    @ObservedObject var app: BorkAppModel

    var body: some View {
        let files = app.state.room?.files ?? []
        if files.isEmpty {
            Label(app.t("暂无文件传输", "No transfers yet"), systemImage: "tray")
                .foregroundStyle(.secondary)
        } else {
            List(files.reversed(), id: \.id) { file in
                VStack(alignment: .leading, spacing: 8) {
                    Text(file.name).font(.headline)
                    Text(details(file)).font(.subheadline).foregroundStyle(.secondary)
                    actions(file)
                }
                .padding(.vertical, 6)
            }
        }
    }

    private func details(_ file: BorkUI.Transfer) -> String {
        let member = app.state.room?.members.first { $0.id == file.peer }
        let peer = member?.displayName ?? String(file.peer.prefix(8))
        let who = file.outgoing ? app.t("发给 \(peer)", "To \(peer)") : app.t("来自 \(peer)", "From \(peer)")
        let size = ByteCountFormatter.string(fromByteCount: file.size, countStyle: .file)
        return "\(who) · \(size) · \(app.model.transferStatusText(file: file))"
    }

    @ViewBuilder private func actions(_ file: BorkUI.Transfer) -> some View {
        if app.model.exportState(id: file.id) == .retry {
            Button(app.t("重新选择目录", "Choose another folder")) {
                app.host.saveFile(transfer: file.id, name: file.name)
            }
            .buttonStyle(.bordered)
        } else if file.incoming {
            HStack {
                Button(app.t("另存为", "Save as")) { app.host.saveFile(transfer: file.id, name: file.name) }
                    .buttonStyle(.borderedProminent)
                Button(app.t("拒绝", "Decline"), role: .destructive) {
                    app.model.send(op: "reject", value: file.id)
                }
                .buttonStyle(.bordered)
            }
        } else if !file.terminal {
            ProgressView(value: Double(file.transferred), total: Double(max(1, file.size)))
            Button(app.t("取消传输", "Cancel transfer"), role: .destructive) {
                app.model.send(op: "cancel", value: file.id)
            }
            .buttonStyle(.borderless)
        }
    }
}
