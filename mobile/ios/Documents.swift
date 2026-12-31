import UIKit
import UniformTypeIdentifiers
import BorkUI

final class Documents: NSObject, UIDocumentPickerDelegate {
    private struct Target {
        let room: String
        let peer: String?
    }

    private enum Choice {
        case send(String?)
        case receive(String, String)
    }

    private struct Copy {
        let directory: URL
        let path: URL
        let folder: URL?

        private static let cache: URL = {
            // 文件工作队列首次创建副本时清理上次进程留下的暂存目录、硬链接和索引。
            let root = FileManager.default.temporaryDirectory.appendingPathComponent("bork-transfers", isDirectory: true)
            try? FileManager.default.removeItem(at: root)
            return root
        }()

        init(name: String, folder: URL?) throws {
            guard !name.isEmpty, name != ".", name != "..", !name.contains("/"), !name.contains("\\") else {
                throw CocoaError(.fileWriteInvalidFileName)
            }
            directory = Self.cache.appendingPathComponent(UUID().uuidString, isDirectory: true)
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            self.path = directory.appendingPathComponent(name)
            self.folder = folder
        }

        func clean() {
            folder?.stopAccessingSecurityScopedResource()
            try? FileManager.default.removeItem(at: directory)
        }
    }

    private unowned let host: MobileHost
    private let work = DispatchQueue(label: "moe.iii.bork.files", qos: .utility)
    private var sendingTo: Target?
    private var pending = [String: Copy]()
    private var retry = [String: URL]()
    private var saved = [String: (folder: URL, file: URL)]()
    private var preview: (controller: UIDocumentInteractionController, folder: URL)?

    init(host: MobileHost) { self.host = host }

    func pickSource(room: String, peer: String?) {
        sendingTo = Target(room: room, peer: peer)
        showPicker(.data)
    }

    func pickFolder() {
        sendingTo = nil
        showPicker(.folder)
    }

    private func showPicker(_ type: UTType) {
        let picker = UIDocumentPickerViewController(forOpeningContentTypes: [type], asCopy: false)
        picker.allowsMultipleSelection = type == .data
        picker.delegate = self
        host.controller.present(picker, animated: true)
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
        sendingTo = nil
        _ = host.model.takeFolderSelection()
    }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        guard let room = host.model.roomId else { return }
        if let target = sendingTo {
            sendingTo = nil
            guard room == target.room else { return }
            stageFiles(urls.map { (.send(target.peer), $0) }, room: room)
            return
        }
        guard let file = host.model.takeFolderSelection(), let folder = urls.first else { return }
        if let source = retry[file.id] {
            guard folder.startAccessingSecurityScopedResource() else { return reportError(room: room) }
            retry.removeValue(forKey: file.id)
            save(file.id, source: source, folder: folder)
            return
        }
        stageFiles([(.receive(file.id, file.name), folder)], room: room)
    }

    private func stageFiles(_ items: [(Choice, URL)], room: String) {
        work.async { [self] in
            prepare(items, room: room)
        }
    }

    private func prepare(_ items: [(Choice, URL)], room: String) {
        for (choice, url) in items {
            let before = DispatchQueue.main.sync { host.model.state.room }
            guard before?.id == room else { return }
            do {
                let (id, copy) = try stage(choice, room: room, url: url)
                let current = DispatchQueue.main.sync {
                    guard host.model.roomId == room else { return false }
                    if let old = pending.updateValue(copy, forKey: id) { work.async { old.clean() } }
                    refresh(before, registering: true)
                    return true
                }
                guard current else { copy.clean(); return }
            } catch ClientError.File(let code) {
                reportError(room: room, code: code)
            } catch { reportError(room: room) }
        }
    }

    // 云盘项目可能在传输期间改变。读取时由文件提供方协调，哈希与发送使用同一份本地副本。
    private func stage(_ choice: Choice, room: String, url: URL) throws -> (String, Copy) {
        guard url.startAccessingSecurityScopedResource() else { throw CocoaError(.fileReadNoPermission) }
        var staged: Copy?
        do {
            switch choice {
            case .send(let peer):
                let copy = try Copy(name: url.lastPathComponent, folder: nil)
                staged = copy
                try transfer(from: url, to: copy.path)
                let id = try host.client.shareFile(room: room, peer: peer, path: copy.path.path)
                url.stopAccessingSecurityScopedResource()
                return (id, copy)
            case .receive(let id, let name):
                let copy = try Copy(name: name, folder: url)
                staged = copy
                try host.client.acceptFile(room: room, transfer: id, path: copy.path.path)
                return (id, copy)
            }
        } catch {
            if staged?.folder == nil { url.stopAccessingSecurityScopedResource() }
            staged?.clean()
            throw error
        }
    }

    @discardableResult
    private func transfer(from: URL, to: URL) throws -> URL {
        var coordination: NSError?
        var result: Result<URL, Error>?
        NSFileCoordinator().coordinate(readingItemAt: from, options: [], writingItemAt: to,
                                       options: [], error: &coordination) { source, target in
            result = Result {
                let meta = try source.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey])
                guard meta.isRegularFile == true, (meta.fileSize ?? 0) <= 1 << 30 else {
                    throw CocoaError(.fileReadTooLarge)
                }
                try FileManager.default.copyItem(at: source, to: target)
                return target
            }
        }
        if let coordination { throw coordination }
        guard let result else { throw CocoaError(.fileWriteUnknown) }
        return try result.get()
    }

    func refresh(_ previous: BorkUI.Room?, registering: Bool = false) {
        if let previous, previous.id != host.model.roomId {
            sendingTo = nil
            saved.removeAll()
            if let preview {
                preview.controller.dismissPreview(animated: false)
                preview.controller.dismissMenu(animated: false)
                closePreview(preview.controller)
            }
            for source in retry.values {
                work.async { try? FileManager.default.removeItem(at: source.deletingLastPathComponent()) }
            }
            retry.removeAll()
        }
        for (id, copy) in pending {
            guard let status = host.model.transferResult(id: id, previous: previous, registering: registering) else { continue }
            pending.removeValue(forKey: id)
            if status == "completed", let folder = copy.folder {
                save(id, source: copy.path, folder: folder)
            } else if status == "evicted", let folder = copy.folder, let previous {
                checkDownload(id, copy: copy, folder: folder, previous: previous)
            } else {
                work.async { copy.clean() }
            }
        }
    }

    private func checkDownload(_ id: String, copy: Copy, folder: URL, previous: BorkUI.Room) {
        work.async { [self] in
            // 引擎校验通过后才将临时文件提交到本次接收的独占路径。
            guard FileManager.default.fileExists(atPath: copy.path.path) else { return copy.clean() }
            DispatchQueue.main.async { [self] in
                if host.model.restoreDownload(id: id, previous: previous) {
                    save(id, source: copy.path, folder: folder)
                } else {
                    work.async { copy.clean() }
                }
            }
        }
    }

    private func save(_ id: String, source: URL, folder: URL) {
        let room = host.model.roomId
        host.model.saving(id: id)
        work.async { [self] in
            defer { folder.stopAccessingSecurityScopedResource() }
            let target = try? transfer(from: source, to: destination(source, in: folder))
            DispatchQueue.main.async { [self] in
                let current = host.model.roomId == room
                if current {
                    if let target { remember(id, file: target, folder: folder) }
                    host.model.saveResult(id: id, savedName: target?.lastPathComponent)
                }
                if current && target == nil {
                    retry[id] = source
                } else {
                    work.async { try? FileManager.default.removeItem(at: source.deletingLastPathComponent()) }
                }
            }
        }
    }

    private func remember(_ id: String, file: URL, folder: URL) {
        let visible = Set(host.model.state.room?.files.map(\.id) ?? [])
        saved = saved.filter { visible.contains($0.key) }
        saved[id] = (folder, file)
    }

    private func destination(_ source: URL, in folder: URL) -> URL {
        var url = folder.appendingPathComponent(source.lastPathComponent)
        let stem = source.deletingPathExtension().lastPathComponent
        var number = 2
        // 文件选择器只授权一个目录。保留现有文件，最终复制仍由 copyItem 拒绝覆盖。
        while FileManager.default.fileExists(atPath: url.path) {
            url = folder.appendingPathComponent("\(stem) (\(number))")
            if !source.pathExtension.isEmpty { url.appendPathExtension(source.pathExtension) }
            number += 1
        }
        return url
    }

    private func reportError(room: String, code: String = "file") {
        DispatchQueue.main.async {
            if self.host.model.roomId == room { self.host.model.notifyUser(code: code) }
        }
    }
}

extension Documents: UIDocumentInteractionControllerDelegate {
    func showSavedFile(id: String) {
        guard preview == nil, let view = host.controller.viewIfLoaded else { return }
        // 目录由系统选择器授权。预览期间单独持有权限，关闭预览后立即释放。
        guard let item = saved[id], item.folder.startAccessingSecurityScopedResource() else {
            return host.model.notifyUser(code: "openFolderFailed")
        }
        let controller = UIDocumentInteractionController(url: item.file)
        controller.delegate = self
        preview = (controller, item.folder)
        if controller.presentPreview(animated: true) { return }
        let anchor = CGRect(x: view.bounds.midX, y: view.bounds.midY, width: 1, height: 1)
        if !controller.presentOptionsMenu(from: anchor, in: view, animated: true) {
            closePreview(controller)
            host.model.notifyUser(code: "openFolderFailed")
        }
    }

    func documentInteractionControllerViewControllerForPreview(_ controller: UIDocumentInteractionController) -> UIViewController {
        host.controller
    }

    func documentInteractionControllerDidEndPreview(_ controller: UIDocumentInteractionController) {
        closePreview(controller)
    }

    func documentInteractionControllerDidDismissOptionsMenu(_ controller: UIDocumentInteractionController) {
        closePreview(controller)
    }

    private func closePreview(_ controller: UIDocumentInteractionController) {
        guard preview?.controller === controller else { return }
        preview?.folder.stopAccessingSecurityScopedResource()
        preview = nil
    }
}
