import SwiftUI
import PhotosUI
import BorkUI

struct ChatAttachments: View {
    @ObservedObject var app: BorkAppModel
    @Binding var selection: PhotosPickerItem?
    @SwiftUI.State private var choosePhoto = false

    var body: some View {
        Menu {
            Button { choosePhoto = true } label: {
                Label(app.t("发送图片", "Send photo"), systemImage: "photo")
            }
            Button { app.model.sendFile() } label: {
                Label(app.t("发送文件", "Send files"), systemImage: "doc.text")
            }
        } label: {
            Image(systemName: "paperclip").font(.title3).frame(width: 44, height: 44)
        }
        .accessibilityLabel(app.t("添加附件", "Attach"))
        .photosPicker(isPresented: $choosePhoto, selection: $selection, matching: .images)
    }
}

struct FileSummary<Sender: View>: View {
    let app: BorkAppModel
    let file: BorkUI.Transfer
    let time: Text
    let sender: Sender

    @ViewBuilder var body: some View {
        let action = app.model.fileAction(file: file)
        switch action {
        case .download, .retry:
            Button { app.model.saveFile(file: file) } label: { content }
                .buttonStyle(.plain)
                .accessibilityHint(app.t("选择保存位置", "Choose where to save"))
        case .reveal:
            Button { app.model.showSavedFile(file: file) } label: { content }
                .buttonStyle(.plain)
                .accessibilityHint(app.t("查看已保存的文件", "View saved file"))
        case .decide:
            Menu {
                Button { app.model.saveFile(file: file) } label: {
                    Label(app.t("接收…", "Accept…"), systemImage: "arrow.down.to.line")
                }
                .disabled(app.model.senderOffline(file: file))
                Button(role: .destructive) { app.model.send(op: "reject", value: file.id) } label: {
                    Label(app.t("拒绝", "Decline"), systemImage: "xmark")
                }
            } label: { content }
        // Kotlin/Native 按下划线分词，CancelSend 会作为一个单词导出。
        case .cancelsend, .canceldownload:
            let title = action == .cancelsend
                ? app.t("取消发送", "Cancel sending") : app.t("取消下载", "Cancel download")
            Menu {
                Button(role: .destructive) { app.model.send(op: "cancel", value: file.id) } label: {
                    Label(title, systemImage: "xmark.circle")
                }
            } label: { content }
        default:
            content
        }
    }

    private var content: some View {
        let failed = app.model.showFileError(file: file)
        let available = file.incoming && !app.model.senderOffline(file: file)
        return Grid(alignment: .leading, verticalSpacing: 3) {
            sender.gridCellUnsizedAxes(.horizontal)
            HStack(spacing: 8) {
                icon.frame(width: 24).accessibilityHidden(true)
                Grid(alignment: .leading, horizontalSpacing: 10, verticalSpacing: 3) {
                    Text(verbatim: app.model.fileName(file: file))
                        .font(.subheadline.weight(.semibold)).foregroundStyle(.primary)
                        .lineLimit(1).truncationMode(.middle)
                    GridRow(alignment: .bottom) {
                        Text(app.model.fileDetails(file: file))
                            .font(.caption)
                            .foregroundStyle(failed ? Color.red : available ? Color.accentColor : Color.secondary)
                            .lineLimit(2).minimumScaleFactor(0.9)
                            .fixedSize(horizontal: false, vertical: true)
                        time.fixedSize().foregroundStyle(.secondary).gridColumnAlignment(.trailing)
                    }
                }
            }
            .padding(.horizontal, 9).padding(.vertical, 5)
        }
        .padding(4)
        .contentShape(Rectangle())
    }

    @ViewBuilder private var icon: some View {
        if file.showProgress {
            ZStack {
                Circle().stroke(Color.accentColor.opacity(0.16), lineWidth: 2)
                Circle().trim(from: 0, to: CGFloat(file.progress))
                    .stroke(Color.accentColor, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                    .rotationEffect(.degrees(-90))
            }
            .frame(width: 20, height: 20)
        } else {
            Image(systemName: "doc.text").font(.title2).foregroundStyle(.tint)
        }
    }
}
