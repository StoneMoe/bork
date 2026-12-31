import SwiftUI
import BorkUI

extension MemberName {
    var styled: Text {
        guard !suffix.isEmpty else { return Text(verbatim: nickname) }
        var tag = AttributedString(suffix)
        tag.foregroundColor = Color.secondary
        return Text(AttributedString(nickname) + tag)
    }
}

struct RoomView: View {
    @Environment(\.colorScheme) private var scheme
    @ObservedObject var app: BorkAppModel
    let room: BorkUI.Room
    @ObservedObject var draft: ChatDraft

    private var warningColor: Color {
        scheme == .dark
            ? Color(red: 225 / 255, green: 184 / 255, blue: 103 / 255)
            : Color(red: 119 / 255, green: 88 / 255, blue: 24 / 255)
    }

    var body: some View {
        List {
            Section {
                NavigationLink(value: Page.chat) {
                    Label {
                        VStack(alignment: .leading, spacing: 3) {
                            HStack {
                                Text(app.t("聊天", "Chat"))
                                if app.model.chatUnread {
                                    Circle().fill(.tint).frame(width: 9, height: 9)
                                        .accessibilityLabel(app.t("有新消息", "New messages"))
                                }
                            }
                            Text(app.model.chatPreview(hasDraft: !draft.message.isEmpty || draft.photo != nil))
                                .font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
                        }
                    } icon: {
                        Image(systemName: "bubble.left.and.bubble.right")
                    }
                }
            }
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
        let active = peer?.connected ?? true
        let speaking = active && (peer?.speaking ?? app.state.audio.speaking)
        let nickname = app.state.nickname
        let name = peer.map { app.model.memberName(peer: $0).styled }
            ?? Text(verbatim: nickname.isEmpty ? app.t("我", "Me") : nickname)
        let connection = app.model.memberConnection(peer: peer)
        return HStack(spacing: 10) {
            Image(systemName: speaking ? "waveform" : "person.fill")
                .foregroundStyle(speaking ? Color.green : Color.secondary)
                .frame(width: 24)
                .accessibilityLabel(app.t("正在发言", "Speaking"))
                .accessibilityHidden(!speaking)
            VStack(alignment: .leading, spacing: 4) {
                name.lineLimit(2)
                HStack(spacing: 6) {
                    Text(connection.text)
                        .foregroundStyle(connection.warning ? warningColor : Color.secondary)
                        .accessibilityLabel(connection.spoken)
                    if active && (peer?.muted ?? app.state.muted) {
                        Image(systemName: "mic.slash.fill")
                            .accessibilityLabel(app.t("麦克风已静音", "Microphone muted"))
                    }
                    if active && (peer?.playbackMuted ?? app.state.playbackMuted) {
                        Image(systemName: "speaker.slash.fill")
                            .accessibilityLabel(app.t("扬声器已静音", "Sound muted"))
                    }
                }
                .font(.subheadline).foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if active, let peer, peer.screen != nil {
                Button { app.host.watch(peer: peer.id) } label: {
                    Label(app.t("观看共享", "Watch screen"), systemImage: "play.rectangle")
                        .frame(width: 44, height: 44)
                }
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
            }
        }
        .padding(.vertical, 4)
    }

    private var controls: some View {
        HStack(spacing: 18) { CallActions(app: app) }
            .buttonBorderShape(.capsule)
            .labelStyle(.iconOnly)
            .font(.title2)
            .controlSize(.large)
    }
}

struct CallActions: View {
    @ObservedObject var app: BorkAppModel

    var body: some View {
        let muted = app.state.muted
        let silent = app.state.playbackMuted
        Group {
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
    }
}
