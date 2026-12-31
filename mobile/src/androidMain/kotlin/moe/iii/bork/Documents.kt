package moe.iii.bork

import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import kotlinx.coroutines.*
import moe.iii.bork.bindings.ClientException
import java.io.File
import java.nio.file.Files
import java.nio.file.LinkOption

// Android 文档可能来自云盘。发送前复制到只读的私有快照，接收文件通过摘要校验后才写入目标目录。
internal class Documents(private val app: BorkApplication, private val scope: CoroutineScope) {
    private val resolver = app.contentResolver
    private val work = Dispatchers.IO.limitedParallelism(2)
    private val pending = mutableMapOf<String, Copy>()
    private val retry = mutableMapOf<String, Copy>()
    private val savedFolders = mutableMapOf<String, Uri>()
    private var report: ByteArray? = null
    private class Target(val room: String, val peer: String?)
    private var sendingTo: Target? = null

    fun pickSource(room: String, peer: String?) {
        val activity = app.activity ?: return
        sendingTo = Target(room, peer)
        activity.pickFile.launch(arrayOf("*/*"))
    }

    fun saveDiagnostics() {
        // 打开系统选择器会让应用进入后台，先取得用户点击时的诊断信息。
        scope.launch {
            try {
                val version = app.model.version
                val bytes = withContext(work) { "Bork $version\n${app.client.diagnostics()}".encodeToByteArray() }
                if (report != null) return@launch
                report = bytes
                checkNotNull(app.activity).createReport.launch("Bork-diagnostics.txt")
            } catch (_: Exception) {
                report = null
                app.model.notifyUser("diagnosticsFailed")
            }
        }
    }

    fun writeDiagnostics(uri: Uri?) {
        val bytes = report
        report = null
        if (uri == null) return
        if (bytes == null) return app.model.notifyUser("diagnosticsFailed")
        scope.launch {
            try {
                withContext(work) {
                    checkNotNull(resolver.openOutputStream(uri)).use { it.write(bytes) }
                }
                app.model.notifyUser("saved")
            } catch (_: Exception) {
                app.model.notifyUser("diagnosticsFailed")
            }
        }
    }

    private class Copy(val path: File, val destination: Uri?) {
        fun clean() {
            path.delete()
            path.parentFile?.delete()
        }
    }

    private val transferCache by lazy {
        // 首次收发在文件线程清理上次进程留下的副本、硬链接和索引。lazy 让并发任务等待同一次清理。
        val root = app.cacheDir.toPath().resolve("bork-transfers")
        if (Files.exists(root, LinkOption.NOFOLLOW_LINKS)) {
            Files.walk(root).use { paths ->
                paths.sorted(Comparator.reverseOrder()).forEach { Files.deleteIfExists(it) }
            }
        }
        root
    }

    private fun temp(name: String, tree: Uri? = null): Copy {
        require(name.isNotBlank() && name != "." && name != ".." && '/' !in name && '\\' !in name)
        val dir = Files.createTempDirectory(Files.createDirectories(transferCache), "transfer-").toFile()
        return Copy(File(dir, name), tree)
    }

    fun send(uris: List<Uri>) {
        val target = sendingTo ?: return
        sendingTo = null
        if (uris.isEmpty() || app.model.roomId != target.room) return
        stage(target.room, uris) { uri ->
            val name = displayName(uri) ?: "file"
            val copy = temp(name)
            try {
                importFile(uri, copy.path)
                app.client.shareFile(target.room, target.peer, copy.path.absolutePath) to copy
            } catch (e: Exception) {
                copy.clean()
                throw e
            }
        }
    }

    fun receive(tree: Uri?) {
        val file = app.model.takeFolderSelection() ?: return
        val room = app.model.roomId ?: return
        if (tree == null) return
        retry.remove(file.id)?.let { return save(file.id, it, tree) }
        stage(room, listOf(tree)) { destination ->
            val copy = temp(file.name, destination)
            try {
                app.client.acceptFile(room, file.id, copy.path.absolutePath)
                file.id to copy
            } catch (e: Exception) {
                copy.clean()
                throw e
            }
        }
    }

    fun showSavedFile(id: String) {
        // 只请求文件管理器显示目标目录，不把收到的文件交给其他程序执行。
        runCatching {
            val tree = checkNotNull(savedFolders[id])
            val folder = DocumentsContract.buildDocumentUri(checkNotNull(tree.authority), DocumentsContract.getTreeDocumentId(tree))
            val intent = Intent(Intent.ACTION_VIEW).setDataAndType(folder, DocumentsContract.Document.MIME_TYPE_DIR)
            checkNotNull(app.activity).startActivity(intent)
        }.onFailure { app.model.notifyUser("openFolderFailed") }
    }

    private fun stage(room: String, uris: List<Uri>, action: (Uri) -> Pair<String, Copy>) {
        scope.launch {
            for (uri in uris) {
                val before = app.model.state.room
                if (before?.id != room) break
                val (id, copy) = runCatching { withContext(work) { action(uri) } }
                    .onFailure { error ->
                        if (app.model.roomId == room) app.model.notifyUser((error as? ClientException.File)?.code ?: "file")
                    }
                    .getOrNull() ?: continue
                if (app.model.roomId != room) {
                    withContext(work) { copy.clean() }
                    break
                }
                pending.put(id, copy)?.let { old -> scope.launch(work) { old.clean() } }
                refresh(before, registering = true)
            }
        }
    }

    private fun importFile(uri: Uri, path: File) {
        checkNotNull(resolver.openInputStream(uri)).use { input ->
            path.outputStream().buffered().use { output ->
                val buffer = ByteArray(64 * 1024)
                var total = 0L
                while (true) {
                    val n = input.read(buffer)
                    if (n < 0) break
                    total += n
                    require(total <= 1L shl 30)
                    output.write(buffer, 0, n)
                }
            }
        }
    }

    fun refresh(previous: Room?, registering: Boolean = false) {
        if (previous != null && previous.id != app.model.roomId) {
            sendingTo = null
            savedFolders.clear()
            retry.values.forEach { copy -> scope.launch(work) { copy.clean() } }
            retry.clear()
        }
        if (savedFolders.isNotEmpty() && previous?.files != app.model.state.room?.files) {
            savedFolders.keys.retainAll(app.model.state.room?.files.orEmpty().map { it.id })
        }
        val iterator = pending.iterator()
        while (iterator.hasNext()) {
            val (id, copy) = iterator.next()
            val status = app.model.transferResult(id, previous, registering) ?: continue
            iterator.remove()
            val tree = copy.destination
            when {
                tree != null && status == "completed" -> save(id, copy, tree)
                tree != null && status == "evicted" && previous != null -> checkDownload(id, copy, tree, previous)
                else -> scope.launch(work) { copy.clean() }
            }
        }
    }

    private fun checkDownload(id: String, copy: Copy, tree: Uri, previous: Room) {
        scope.launch {
            // 引擎校验通过后才将临时文件提交到本次接收的独占路径。
            val committed = withContext(work) { copy.path.isFile }
            if (committed && app.model.restoreDownload(id, previous)) save(id, copy, tree)
            else withContext(work) { copy.clean() }
        }
    }

    private fun save(id: String, copy: Copy, tree: Uri) {
        val room = app.model.roomId
        app.model.saving(id)
        scope.launch {
            val result = runCatching { withContext(work) { export(copy.path, tree) } }
            val current = room == app.model.roomId
            if (current && result.isSuccess) savedFolders[id] = tree
            if (current) app.model.saveResult(id, result.getOrNull())
            if (current && result.isFailure) retry[id] = copy
            else withContext(work) { copy.clean() }
        }
    }

    private fun displayName(uri: Uri) =
        resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { if (it.moveToFirst()) it.getString(0) else null }

    private fun export(path: File, tree: Uri): String {
        val folder = DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree))
        val uri = checkNotNull(DocumentsContract.createDocument(resolver, folder, "application/octet-stream", path.name))
        try {
            checkNotNull(resolver.openOutputStream(uri)).use { output ->
                path.inputStream().use { it.copyTo(output) }
            }
        } catch (e: Exception) {
            // 只清理由本次 createDocument 创建、尚未写完的文档。
            runCatching { DocumentsContract.deleteDocument(resolver, uri) }
            throw e
        }
        // 文档提供方可能为重名文件改名。查询失败不影响已写完的文档。
        return runCatching { displayName(uri) }.getOrNull() ?: path.name
    }
}
