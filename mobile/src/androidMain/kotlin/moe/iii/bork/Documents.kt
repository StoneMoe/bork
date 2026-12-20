package moe.iii.bork

import android.net.Uri
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import kotlinx.coroutines.*
import java.io.File
import java.nio.file.Files

// Android 文档可能来自云盘。发送前复制到只读的私有快照，接收文件通过摘要校验后才写入目标目录。
internal class Documents(private val app: BorkApplication, private val scope: CoroutineScope) {
    private val resolver = app.contentResolver
    private val work = Dispatchers.IO.limitedParallelism(2)
    private val pending = mutableMapOf<String, Copy>()
    private val retry = mutableMapOf<String, Copy>()
    private var report: ByteArray? = null
    var sendingTo: String? = null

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

    private fun temp(name: String, tree: Uri? = null): Copy {
        require(name.isNotBlank() && name != "." && name != ".." && '/' !in name && '\\' !in name)
        val dir = Files.createTempDirectory(app.cacheDir.toPath(), "transfer-").toFile()
        return Copy(File(dir, name), tree)
    }

    fun send(uris: List<Uri>) {
        val peer = sendingTo ?: return
        sendingTo = null
        if (uris.isEmpty()) return
        stage(uris) { uri ->
            val name = displayName(uri) ?: "file"
            val copy = temp(name)
            try {
                importFile(uri, copy.path)
                app.client.offerFile(peer, copy.path.absolutePath) to copy
            } catch (e: Exception) {
                copy.clean()
                throw e
            }
        }
    }

    fun receive(tree: Uri?) {
        val files = app.model.takeFolderSelection()
        if (tree == null) return
        val single = files.singleOrNull()
        if (single != null) {
            retry.remove(single.id)?.let {
                save(single.id, it, tree)
                return
            }
        }
        stage(files) { file ->
            val copy = temp(file.name, tree)
            try {
                app.client.acceptFile(file.id, copy.path.absolutePath)
                file.id to copy
            } catch (e: Exception) {
                copy.clean()
                throw e
            }
        }
    }

    private fun <T> stage(items: List<T>, action: (T) -> Pair<String, Copy>) {
        val room = app.model.roomId ?: return
        scope.launch {
            var opened = false
            for (item in items) {
                if (app.model.roomId != room) break
                val (id, copy) = runCatching { withContext(work) { action(item) } }
                    .onFailure { app.model.notifyUser("file") }
                    .getOrNull() ?: continue
                if (app.model.roomId != room) {
                    withContext(work) { copy.clean() }
                    break
                }
                pending[id] = copy
                if (copy.destination == null && !opened) {
                    app.open(Page.Files)
                    opened = true
                }
                refresh()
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

    fun refresh() {
        if (!app.model.inRoom) {
            sendingTo = null
            retry.values.forEach { copy -> scope.launch(work) { copy.clean() } }
            retry.clear()
        }
        val iterator = pending.iterator()
        while (iterator.hasNext()) {
            val (id, copy) = iterator.next()
            val status = app.model.transferStatus(id)
            if (app.model.inRoom && status !in terminal) continue
            iterator.remove()
            if (status == "completed" && copy.destination != null) save(id, copy, copy.destination)
            else scope.launch(work) { copy.clean() }
        }
    }

    private fun save(id: String, copy: Copy, tree: Uri) {
        val room = app.model.roomId
        app.model.saving(id)
        scope.launch {
            val result = runCatching { withContext(work) { export(copy.path, tree) } }
            val current = room == app.model.roomId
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

    companion object {
        private val terminal = setOf("completed", "failed", "rejected", "canceled")
    }
}
