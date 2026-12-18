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
    var receiving: Pair<String, String>? = null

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

    fun send(uri: Uri?) {
        val peer = sendingTo ?: return
        sendingTo = null
        if (uri == null) return
        stage {
            val name = resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                ?.use { if (it.moveToFirst()) it.getString(0) else null } ?: "file"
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
        val (id, name) = receiving ?: return
        receiving = null
        if (tree == null) return
        retry.remove(id)?.let {
            save(id, it, tree)
            return
        }
        stage {
            val copy = temp(name, tree)
            try {
                app.client.acceptFile(id, copy.path.absolutePath)
                id to copy
            } catch (e: Exception) {
                copy.clean()
                throw e
            }
        }
    }

    private fun stage(action: () -> Pair<String, Copy>) {
        val room = app.model.roomId ?: return
        scope.launch {
            runCatching { withContext(work) { action() } }
                .onSuccess { (id, copy) ->
                    if (app.model.roomId != room) {
                        withContext(work) { copy.clean() }
                        return@onSuccess
                    }
                    pending[id] = copy
                    if (copy.destination == null) app.open(Page.Files)
                    refresh()
                }
                .onFailure { app.model.notifyUser("file") }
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
            receiving = null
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
            if (current) app.model.saveResult(id, result.isSuccess)
            if (current && result.isFailure) retry[id] = copy
            else withContext(work) { copy.clean() }
        }
    }

    private fun export(path: File, tree: Uri) {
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
    }

    companion object {
        private val terminal = setOf("completed", "failed", "rejected", "canceled")
    }
}
