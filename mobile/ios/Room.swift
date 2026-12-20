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
                    Button(action: app.host.showInvite) {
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
        let incoming = app.model.incomingFiles.count
        if files.isEmpty {
            Label(app.t("暂无文件传输", "No transfers yet"), systemImage: "tray")
                .foregroundStyle(.secondary)
        } else {
            List(files.reversed(), id: \.id) { file in
                let selectable = incoming > 1 && file.incoming
                VStack(alignment: .leading, spacing: 8) {
                    if selectable {
                        selection(file)
                    } else {
                        HStack {
                            summary(file)
                            if app.model.canDismiss(file: file) {
                                closeButton(file, dismiss: true)
                            } else if !file.incoming && !file.terminal {
                                closeButton(file, dismiss: false)
                            }
                        }
                    }
                    if file.incoming {
                        receiveActions(file, multiple: selectable)
                    } else {
                        status(file)
                            .padding(.leading, app.model.canRetry(file: file) ? 0 : 54)
                    }
                }
                .padding(.vertical, 6)
            }
            .safeAreaInset(edge: .bottom) {
                if incoming > 1 { receiveBar(incoming) }
            }
        }
    }

    private func selection(_ file: BorkUI.Transfer) -> some View {
        let checked = app.model.isSelected(id: file.id)
        return Button { app.model.toggleFile(id: file.id) } label: {
            HStack(spacing: 12) {
                summary(file)
                Image(systemName: checked ? "checkmark.circle.fill" : "circle")
                    .font(.title2)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
        .accessibilityLabel(file.name + ", " + details(file))
        .accessibilityAddTraits(checked ? .isSelected : [])
    }

    private func summary(_ file: BorkUI.Transfer) -> some View {
        let name = app.model.fileName(file: file)
        let ext = (name as NSString).pathExtension.uppercased()
        let tint: Color = switch ext {
        case "WAV", "MP3", "FLAC", "PNG", "JPG": .green
        case "PDF": .red
        default: .blue
        }
        return HStack(spacing: 12) {
            Group {
                if (1...4).contains(ext.count) && ext.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber) }) {
                    Text(ext).font(.caption2.bold()).minimumScaleFactor(0.7).lineLimit(1)
                } else {
                    Image(systemName: "doc")
                }
            }
            .foregroundStyle(tint)
            .frame(width: 42, height: 42)
            .background(tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 10))
            .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(name).font(.headline).foregroundStyle(.primary)
                    .lineLimit(1).truncationMode(.middle)
                Text(details(file)).font(.subheadline).foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(minHeight: 44)
    }

    private func closeButton(_ file: BorkUI.Transfer, dismiss: Bool) -> some View {
        let label = dismiss ? app.t("移除记录", "Dismiss") : app.t("取消传输", "Cancel transfer")
        return Button {
            app.model.send(op: dismiss ? "dismiss" : "cancel", value: file.id)
        } label: {
            Image(systemName: "xmark").foregroundStyle(.secondary)
                .frame(width: 44, height: 44).contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
        .accessibilityLabel(label)
    }

    private func receiveBar(_ incoming: Int) -> some View {
        let count = app.model.selectedFiles.count
        let all = count == incoming
        let action = all ? app.t("全部接收", "Accept all") : app.t("接收所选", "Accept selected")
        let size = app.model.selectedSize
        return HStack(spacing: 12) {
            Button(all ? app.t("取消全选", "Deselect all") : app.t("全选", "Select all")) {
                app.model.selectAllFiles(selected: !all)
            }
            Button { app.model.saveSelected() } label: {
                Text("\(action) (\(count)) · \(size)").frame(maxWidth: .infinity)
            }
            .glassButton(prominent: true)
            .disabled(count == 0)
        }
        .controlSize(.large)
        .padding(.horizontal).padding(.vertical, 10)
        .background(.bar)
    }

    private func details(_ file: BorkUI.Transfer) -> String {
        let member = app.state.room?.members.first { $0.id == file.peer }
        let peer = member?.displayName ?? String(file.peer.prefix(8))
        let who = file.outgoing ? app.t("发给 \(peer)", "To \(peer)") : app.t("来自 \(peer)", "From \(peer)")
        return "\(who) · \(file.sizeText)"
    }

    private func receiveActions(_ file: BorkUI.Transfer, multiple: Bool) -> some View {
        HStack(spacing: 12) {
            Spacer()
            Button(app.t("拒绝", "Decline"), role: .destructive) {
                app.model.send(op: "reject", value: file.id)
            }
            .buttonStyle(.borderless)
            let label = multiple ? app.t("另存为", "Save as") : app.t("接收", "Accept")
            let save = Button(label) { app.model.saveFile(file: file) }
            if multiple { save.buttonStyle(.bordered) }
            else { save.buttonStyle(.borderedProminent) }
        }
    }

    @ViewBuilder private func status(_ file: BorkUI.Transfer) -> some View {
        let retry = app.model.canRetry(file: file)
        let failed = retry || file.status == "failed"
        HStack {
            Text(app.model.transferStatusText(file: file))
                .foregroundStyle(failed ? Color.red : Color.secondary)
            Spacer()
            if retry {
                Button(app.t("重新选择目录", "Choose another folder")) {
                    app.model.saveFile(file: file)
                }
                .buttonStyle(.bordered)
            } else if file.showProgress {
                Text(file.percent).monospacedDigit().foregroundStyle(.tint)
            }
        }
        .font(.subheadline)
        if file.showProgress {
            ProgressView(value: Double(file.progress))
        }
    }
}
