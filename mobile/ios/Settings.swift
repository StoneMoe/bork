import SwiftUI
import UniformTypeIdentifiers
import BorkUI

struct DiagnosticReport: FileDocument {
    static let readableContentTypes: [UTType] = [.plainText]
    private let data: Data

    init(_ text: String) { data = Data(text.utf8) }

    init(configuration: ReadConfiguration) throws {
        guard let data = configuration.file.regularFileContents else { throw CocoaError(.fileReadCorruptFile) }
        self.data = data
    }

    func fileWrapper(configuration: WriteConfiguration) -> FileWrapper {
        FileWrapper(regularFileWithContents: data)
    }
}

struct SettingsView: View {
    private enum Tab { case voice, preferences, diagnostics }

    @ObservedObject var app: BorkAppModel
    @SwiftUI.State private var tab = Tab.voice
    @SwiftUI.State private var viaTunnel: Bool?

    var body: some View {
        Form {
            Picker(app.t("设置", "Settings"), selection: Binding(get: { tab }, set: { next in
                if next == .diagnostics && tab != next { viaTunnel = publicRouteUsesTunnel() }
                tab = next
            })) {
                Text(app.t("语音", "Voice")).tag(Tab.voice)
                Text(app.t("偏好", "Preferences")).tag(Tab.preferences)
                Text(app.t("诊断", "Diagnostics")).tag(Tab.diagnostics)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .listRowInsets(EdgeInsets())
            .listRowBackground(Color.clear)

            switch tab {
            case .voice: voice
            case .preferences: preferences
            case .diagnostics: diagnostics
            }
        }
        .scrollDismissesKeyboard(.interactively)
    }

    @ViewBuilder
    private var voice: some View {
        let audio = app.state.audio
        Section(app.t("音量", "Volume")) {
            GainSlider(title: app.t("扬声器", "Speaker"), gain: audio.outputGain) {
                app.model.gain(op: "outputGain", value: $0)
            }
            GainSlider(title: app.t("麦克风", "Microphone"), gain: audio.inputGain) {
                app.model.gain(op: "inputGain", value: $0)
            }
            if audio.capture {
                ProgressView(value: Double(audio.level), total: 100) {
                    Text(app.t("输入电平", "Input level"))
                }
                .tint(audio.clipped ? .red : .green)
            }
            if app.model.denied {
                Button(app.t("在系统设置中允许录音", "Allow recording in Settings"), action: app.host.permissions)
            }
        }
        if app.model.inRoom {
            Section {
                Toggle(app.t("本次通话在后台继续", "Keep this call in the background"),
                       isOn: Binding(get: { app.model.keepCall },
                                     set: { app.host.backgroundCall(enabled: $0) }))
            } footer: {
                Text(app.t("切到游戏后保持当前麦克风状态。离房后自动关闭。",
                           "Keep the current microphone state when switching apps. Resets when you leave."))
            }
        }
        Section(app.t("语音处理", "Voice processing")) {
            toggle("echo", audio.echo, app.t("回声消除", "Echo cancellation"),
                   app.t("减少麦克风收录的扬声器声音。", "Reduce speaker audio picked up by the microphone."))
            toggle("noise", audio.noise, app.t("智能降噪", "Noise suppression"),
                   app.t("降低键盘和风扇等背景噪声。", "Reduce keyboard, fan and other background noise."))
            toggle("normalize", audio.normalize, app.t("响度平衡", "Volume normalization"),
                   app.t("平衡不同成员的音量。", "Balance the volume of different speakers."))
        }
    }

    private func toggle(_ op: String, _ enabled: Bool, _ title: String, _ hint: String) -> some View {
        Toggle(isOn: Binding(get: { enabled }, set: { app.model.set(op: op, value: $0) })) {
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                Text(hint).font(.footnote).foregroundStyle(.secondary)
            }
        }
    }

    @ViewBuilder
    private var preferences: some View {
        let system = app.t("跟随系统", "System")
        Section(app.t("昵称", "Nickname")) {
            NicknameField(app: app).id(app.state.nickname)
        }
        Section {
            Picker(app.t("主题", "Theme"), selection: selection("theme", app.state.theme)) {
                Text(system).tag("system")
                Text(app.t("浅色", "Light")).tag("light")
                Text(app.t("深色", "Dark")).tag("dark")
            }
            Picker(app.t("语言", "Language"), selection: selection("language", app.state.language)) {
                Text(system).tag("auto")
                Text("简体中文").tag("zh-CN")
                Text("English").tag("en")
            }
        }
        .pickerStyle(.menu)
        SoftwareSection(app: app)
    }

    private func selection(_ op: String, _ value: String) -> Binding<String> {
        Binding(get: { value }, set: { app.model.send(op: op, value: $0) })
    }

    @ViewBuilder
    private var diagnostics: some View {
        Section(app.t("当前状态", "Status")) {
            LabeledContent(app.t("房间连接", "Room connections"), value: connections)
            LabeledContent(app.t("公网出口", "Internet route"), value: tunnelStatus)
            LabeledContent(app.t("音频设备", "Audio devices"), value: audioStatus)
            if let issue = app.state.issue {
                Text(app.message(issue)).foregroundStyle(.red)
            }
        }
        Section {
            Button(action: app.host.saveDiagnostics) {
                Label(app.t("另存为…", "Save as…"), systemImage: "square.and.arrow.down")
            }
        } header: {
            Text(app.t("诊断报告", "Diagnostic report"))
        } footer: {
            Text(app.t("报告包含近期日志、本机和其他成员的 IP 地址。请仅与可信的人分享。",
                       "The report includes recent logs and IP addresses for you and other members. Share it only with people you trust."))
        }
    }

    private var tunnelStatus: String {
        guard let viaTunnel else { return app.t("无法判断", "Unknown") }
        return viaTunnel ? app.t("检测到隧道", "Tunnel detected") : app.t("未检测到隧道", "No tunnel detected")
    }

    private var connections: String {
        guard let peers = app.state.room?.members else { return app.t("未加入房间", "Outside a room") }
        let direct = peers.filter(\.direct).count
        let relayed = peers.count - direct
        return app.t("直连 \(direct) · 转发 \(relayed)", "\(direct) direct · \(relayed) via peers")
    }

    private var audioStatus: String {
        if app.state.audio.capture { return app.t("采集和播放", "Capture and playback") }
        return app.state.audio.running ? app.t("仅播放", "Playback only") : app.t("未启动", "Inactive")
    }
}

private struct NicknameField: View {
    @ObservedObject var app: BorkAppModel
    @SwiftUI.State private var draft: String?
    @FocusState private var focused: Bool

    var body: some View {
        HStack {
            TextField(app.t("输入昵称", "Enter nickname"),
                      text: Binding(get: { draft ?? app.state.nickname }, set: { draft = $0 }))
                .focused($focused)
                .autocorrectionDisabled()
                .submitLabel(.done)
                .onSubmit(save)
            if let draft, draft != app.state.nickname {
                Button(app.t("保存", "Save"), action: save).buttonStyle(.borderless)
            }
        }
    }

    private func save() {
        focused = false
        guard let draft, draft != app.state.nickname else { return }
        app.model.send(op: "nickname", value: draft)
    }
}

private struct GainSlider: View {
    let title: String
    let gain: Int32
    let commit: (Int32) -> Void
    @SwiftUI.State private var draft: Double?

    var body: some View {
        let value = draft ?? Double(gain)
        VStack {
            LabeledContent(title, value: "\(Int(value))%").monospacedDigit()
            Slider(value: Binding(get: { draft ?? Double(gain) }, set: { draft = $0 }),
                   in: 0...200, step: 1) { editing in
                guard !editing, let draft else { return }
                commit(Int32(draft))
                self.draft = nil
            }
            .accessibilityLabel(title)
            .accessibilityValue("\(Int(value))%")
        }
    }
}
