import SwiftUI
import BorkUI

struct SoftwareSection: View {
    @ObservedObject var app: BorkAppModel

    var body: some View {
        Section(app.t("软件更新", "Software Update")) {
            LabeledContent(app.t("当前版本", "Installed version"), value: app.model.version)
            if let info = app.model.updateInfo {
                if info.visible {
                    Button { app.showingUpdate = true } label: {
                        HStack {
                            Label(app.t("发现新版本", "Update available"), systemImage: "arrow.up.circle.fill")
                            Spacer()
                            Image(systemName: "chevron.right").font(.footnote.weight(.semibold))
                                .foregroundStyle(.tertiary)
                        }
                    }
                } else if info.phase == .checking {
                    HStack {
                        Text(app.t("正在检查更新…", "Checking for updates…"))
                        Spacer()
                        ProgressView()
                    }
                } else {
                    LabeledContent {
                        Text(info.phase == .current ? app.t("已是最新版本", "Up to date") :
                             app.t("暂时无法检查", "Couldn’t check for updates"))
                    } label: {
                        Button(app.t("检查更新", "Check for Updates"), action: app.model.checkUpdate)
                    }
                }
            }
        }
    }
}

struct VersionSheet: View {
    @ObservedObject var app: BorkAppModel
    let version: String
    @Environment(\.dynamicTypeSize) private var textSize
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        ViewThatFits(in: .vertical) {
            content
            ScrollView { content.padding(.vertical, 28) }
        }
        .presentationDragIndicator(.visible)
        .presentationDetents(textSize.isAccessibilitySize ? [.large] : [.height(302), .large])
    }

    private var content: some View {
        VStack(spacing: 12) {
            Image(systemName: "arrow.up.circle.fill").font(.largeTitle).foregroundStyle(.blue)
                .accessibilityHidden(true)
            Text(app.t("发现新版本", "Update available"))
                .font(.title2.bold()).accessibilityAddTraits(.isHeader)
            Text(app.t("请从 Bork 主页或 GitHub Releases 下载新版 IPA，签名后安装。",
                       "Download the IPA from the Bork website or GitHub Releases. Sign it before installing."))
                .fixedSize(horizontal: false, vertical: true)
            Text("Bork \(version)").font(.footnote).foregroundStyle(.secondary)
            Button { dismiss() } label: {
                Text(app.t("知道了", "Got it")).frame(maxWidth: .infinity)
            }
            .controlSize(.large).glassButton(prominent: true).padding(.top, 8)
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: 420)
        .padding(.horizontal, 28)
    }
}
