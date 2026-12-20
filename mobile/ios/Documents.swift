import UIKit
import UniformTypeIdentifiers
import BorkUI

final class Documents: NSObject, UIDocumentPickerDelegate {
    private enum Choice {
        case send(String)
        case receive(String, String)
    }

    private struct Copy {
        let directory: URL
        let path: URL
        let folder: URL?

        init(name: String, folder: URL?) throws {
            guard !name.isEmpty, name != ".", name != "..", !name.contains("/"), !name.contains("\\") else {
                throw CocoaError(.fileWriteInvalidFileName)
            }
            directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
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
    private var sendingTo: String?
    private var pending = [String: Copy]()
    private var retry = [String: URL]()

    init(host: MobileHost) { self.host = host }

    func pickSource(_ peer: String) {
        sendingTo = peer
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
        if let peer = sendingTo {
            sendingTo = nil
            stageFiles(urls.map { (.send(peer), $0) }, room: room)
            return
        }
        let files = host.model.takeFolderSelection()
        guard let folder = urls.first else { return }
        if files.count == 1, let id = files.first?.id, let source = retry[id] {
            guard folder.startAccessingSecurityScopedResource() else { return reportError() }
            retry.removeValue(forKey: id)
            save(id, source: source, folder: folder)
            return
        }
        // 每个文件单独持有目录授权，取消或保存时只释放本文件的访问权。
        stageFiles(files.map { (.receive($0.id, $0.name), folder) }, room: room)
    }

    private func stageFiles(_ items: [(Choice, URL)], room: String) {
        work.async { [self] in
            prepare(items, room: room)
        }
    }

    private func prepare(_ items: [(Choice, URL)], room: String) {
        var first = true
        for (choice, url) in items {
            guard DispatchQueue.main.sync(execute: { host.model.roomId == room }) else { return }
            do {
                let (id, copy) = try stage(choice, url: url)
                let current = DispatchQueue.main.sync {
                    guard host.model.roomId == room else { return false }
                    pending[id] = copy
                    if first, case .send = choice { host.open(page: .files) }
                    refresh()
                    return true
                }
                guard current else { copy.clean(); return }
                first = false
            } catch { reportError() }
        }
    }

    // 云盘项目可能在传输期间改变。读取时由文件提供方协调，哈希与发送使用同一份本地副本。
    private func stage(_ choice: Choice, url: URL) throws -> (String, Copy) {
        guard url.startAccessingSecurityScopedResource() else { throw CocoaError(.fileReadNoPermission) }
        var staged: Copy?
        do {
            switch choice {
            case .send(let peer):
                let copy = try Copy(name: url.lastPathComponent, folder: nil)
                staged = copy
                try transfer(from: url, to: copy.path)
                let id = try host.client.offerFile(peer: peer, path: copy.path.path)
                url.stopAccessingSecurityScopedResource()
                return (id, copy)
            case .receive(let id, let name):
                let copy = try Copy(name: name, folder: url)
                staged = copy
                try host.client.acceptFile(transfer: id, path: copy.path.path)
                return (id, copy)
            }
        } catch {
            if staged?.folder == nil { url.stopAccessingSecurityScopedResource() }
            staged?.clean()
            throw error
        }
    }

    @discardableResult
    private func transfer(from: URL, to: URL) throws -> String {
        var coordination: NSError?
        var result: Result<String, Error>?
        NSFileCoordinator().coordinate(readingItemAt: from, options: [], writingItemAt: to,
                                       options: [], error: &coordination) { source, target in
            result = Result {
                let meta = try source.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey])
                guard meta.isRegularFile == true, (meta.fileSize ?? 0) <= 1 << 30 else {
                    throw CocoaError(.fileReadTooLarge)
                }
                try FileManager.default.copyItem(at: source, to: target)
                return target.lastPathComponent
            }
        }
        if let coordination { throw coordination }
        guard let result else { throw CocoaError(.fileWriteUnknown) }
        return try result.get()
    }

    func refresh() {
        if !host.model.inRoom {
            sendingTo = nil
            for source in retry.values {
                work.async { try? FileManager.default.removeItem(at: source.deletingLastPathComponent()) }
            }
            retry.removeAll()
        }
        for (id, copy) in pending {
            let status = host.model.transferStatus(id: id)
            let finished = ["completed", "rejected", "canceled", "failed"].contains(status ?? "")
            if host.model.inRoom && !finished { continue }
            pending.removeValue(forKey: id)
            if status == "completed", let folder = copy.folder {
                save(id, source: copy.path, folder: folder)
            } else {
                work.async { copy.clean() }
            }
        }
    }

    private func save(_ id: String, source: URL, folder: URL) {
        let room = host.model.roomId
        host.model.saving(id: id)
        work.async { [self] in
            defer { folder.stopAccessingSecurityScopedResource() }
            let savedName = try? transfer(from: source, to: destination(source, in: folder))
            DispatchQueue.main.async { [self] in
                let current = host.model.roomId == room
                if current { host.model.saveResult(id: id, savedName: savedName) }
                if current && savedName == nil {
                    retry[id] = source
                } else {
                    work.async { try? FileManager.default.removeItem(at: source.deletingLastPathComponent()) }
                }
            }
        }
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

    private func reportError() {
        DispatchQueue.main.async { self.host.model.notifyUser(code: "file") }
    }
}
