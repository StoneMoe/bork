import SwiftUI
import BorkUI

struct UpdateWebsiteLink: View {
    let model: Model

    var body: some View {
        Link(destination: URL(string: model.websiteUrl)!) {
            Label(model.websiteAction, systemImage: "arrow.up.right")
        }
    }
}

struct SoftwareSection: View {
    @ObservedObject var app: BorkAppModel

    var body: some View {
        Section(app.t("软件更新", "Software Update")) {
            LabeledContent(app.t("当前版本", "Installed version"), value: app.model.version)
            if let info = app.model.updateInfo {
                if info.hasUpdate {
                    Button { app.showingUpdate = true } label: {
                        HStack {
                            Label(info.title(state: app.state), systemImage: "arrow.up.circle.fill")
                            Spacer()
                            Image(systemName: "chevron.right").font(.footnote.weight(.semibold))
                                .foregroundStyle(.tertiary)
                        }
                    }
                } else if info.phase == .checking {
                    HStack {
                        Text(info.title(state: app.state))
                        Spacer()
                        ProgressView()
                    }
                } else {
                    LabeledContent {
                        Text(info.phase == .current ? app.t("已是最新版本", "Up to date") : info.title(state: app.state))
                    } label: {
                        Button(app.t("检查更新", "Check for Updates"), action: app.model.checkUpdate)
                    }
                }
            } else {
                UpdateWebsiteLink(model: app.model)
            }
        }
    }
}

struct VersionSheet: View {
    @ObservedObject var app: BorkAppModel
    @Environment(\.dynamicTypeSize) private var textSize
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        if let info = app.model.updateInfo {
            ViewThatFits(in: .vertical) {
                content(info)
                ScrollView { content(info).padding(.vertical, 28) }
            }
            .presentationDragIndicator(.visible)
            .presentationDetents(textSize.isAccessibilitySize ? [.large] : [.height(info.hasUpdate ? 302 : 220), .large])
        }
    }

    private func content(_ info: UpdateInfo) -> some View {
        VStack(spacing: 12) {
            if info.phase == .checking {
                ProgressView()
            } else if info.hasUpdate {
                Image(systemName: "arrow.up.circle.fill").font(.largeTitle).foregroundStyle(.blue)
                    .accessibilityHidden(true)
            }
            Text(info.title(state: app.state))
                .font(.title2.bold()).accessibilityAddTraits(.isHeader)
            if info.hasUpdate {
                Text(app.t("下载新版 IPA 后，请自行签名安装。",
                           "Sign the new IPA before installing it."))
                    .fixedSize(horizontal: false, vertical: true)
                Text("Bork \(info.version)").font(.footnote).foregroundStyle(.secondary)
            } else if info.phase == .current {
                Text(app.t("请稍后再检查。", "Please check again later."))
                    .foregroundStyle(.secondary)
            }
            if info.hasUpdate {
                UpdateWebsiteLink(model: app.model)
                    .controlSize(.large).glassButton(prominent: true).padding(.top, 8)
            } else if info.phase != .checking {
                let failed = info.phase == .checkfailed
                Button {
                    if failed { app.model.checkUpdate() } else { dismiss() }
                } label: {
                    Text(failed ? app.t("重试", "Try again") : app.t("知道了", "Got it"))
                        .frame(maxWidth: .infinity)
                }
                .controlSize(.large).glassButton(prominent: true).padding(.top, 8)
            }
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: 420)
        .padding(.horizontal, 28)
    }
}
