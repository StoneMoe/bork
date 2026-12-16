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
    private var choice: Choice?
    private var pending = [String: Copy]()
    private var retry = [String: URL]()

    init(host: MobileHost) { self.host = host }

    func pickSource(_ peer: String) {
        choice = .send(peer)
        showPicker(.data)
    }

    func pickFolder(_ id: String, name: String) {
        choice = .receive(id, name)
        showPicker(.folder)
    }

    private func showPicker(_ type: UTType) {
        let picker = UIDocumentPickerViewController(forOpeningContentTypes: [type], asCopy: false)
        picker.delegate = self
        host.controller.present(picker, animated: true)
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) { choice = nil }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        guard let choice, let url = urls.first, let room = host.model.roomId else { return }
        self.choice = nil
        if case .receive(let id, _) = choice, let source = retry[id] {
            guard url.startAccessingSecurityScopedResource() else { return reportError() }
            retry.removeValue(forKey: id)
            save(id, source: source, folder: url)
            return
        }
        work.async { [self] in
            do {
                let (id, copy) = try stage(choice, url: url)
                DispatchQueue.main.async { [self] in
                    guard host.model.roomId == room else {
                        work.async { copy.clean() }
                        return
                    }
                    pending[id] = copy
                    if case .send = choice { host.open(page: .files) }
                    refresh()
                }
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

    private func transfer(from: URL, to: URL) throws {
        var coordination: NSError?
        var result: Result<Void, Error>?
        NSFileCoordinator().coordinate(readingItemAt: from, options: [], writingItemAt: to,
                                       options: [], error: &coordination) { source, target in
            result = Result {
                let meta = try source.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey])
                guard meta.isRegularFile == true, (meta.fileSize ?? 0) <= 1 << 30 else {
                    throw CocoaError(.fileReadTooLarge)
                }
                try FileManager.default.copyItem(at: source, to: target)
            }
        }
        if let coordination { throw coordination }
        guard let result else { throw CocoaError(.fileWriteUnknown) }
        try result.get()
    }

    func refresh() {
        if !host.model.inRoom {
            choice = nil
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
            let result = Result { try transfer(from: source, to: destination(source, in: folder)) }
            DispatchQueue.main.async { [self] in
                let success = (try? result.get()) != nil
                let current = host.model.roomId == room
                if current { host.model.saveResult(id: id, success: success) }
                if current && !success {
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
