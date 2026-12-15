package moe.iii.bork

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

@Composable
internal fun Files(model: Model) = with(model.state) {
    val files = room?.files.orEmpty()
    if (files.isEmpty()) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            Label(t("暂无文件传输", "No transfers yet"))
        }
    }
    LazyColumn(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp),
        contentPadding = PaddingValues(vertical = 12.dp)) {
        items(files.asReversed(), key = { it.id }) { file ->
            Panel {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(file.name, style = MaterialTheme.typography.titleMedium)
                    val peer = room?.members?.find { it.id == file.peer }
                        ?.nickname?.takeIf { it.isNotBlank() } ?: file.peer.take(8)
                    val who = if (file.outgoing) t("发给 $peer", "To $peer") else t("来自 $peer", "From $peer")
                    val export = model.exports[file.id]
                    val status = when (export) {
                        Export.Saving -> t("正在保存", "Saving")
                        Export.Retry -> t("保存失败", "Save failed")
                        null -> status(file.status)
                    }
                    Text("$who · ${fileSize(file.size)} · $status",
                        color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
                    if (export == Export.Retry) {
                        Button({ model.host.saveFile(file.id, file.name) }) {
                            Text(t("重新选择目录", "Choose another folder"))
                        }
                    } else if (!file.terminal) TransferActions(model, file)
                }
            }
        }
    }
}

@Composable
private fun TransferActions(model: Model, file: Transfer) = with(model.state) {
    if (file.incoming) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Button({ model.host.saveFile(file.id, file.name) }) { Text(t("另存为", "Save as")) }
            TextButton({ model.send("reject", file.id) }) { Text(t("拒绝", "Decline")) }
        }
    } else {
        LinearProgressIndicator(progress = { file.transferred / file.size.coerceAtLeast(1).toFloat() },
            modifier = Modifier.fillMaxWidth())
        TextButton({ model.send("cancel", file.id) }) { Text(t("取消传输", "Cancel transfer")) }
    }
}

internal fun fileSize(bytes: Long): String {
    if (bytes < 1024) return "$bytes B"
    val mib = bytes >= 1024 * 1024
    val tenths = bytes * 10 / if (mib) 1024 * 1024 else 1024
    return "${tenths / 10}.${tenths % 10} " + if (mib) "MiB" else "KiB"
}

private fun State.status(code: String) = when (code) {
    "offered" -> t("等待接收", "Pending")
    "accepting", "preparing" -> t("准备中", "Preparing")
    "transferring" -> t("传输中", "Transferring")
    "waiting" -> t("等待确认", "Awaiting confirmation")
    "completed" -> t("已完成", "Completed")
    "rejected" -> t("已拒绝", "Declined")
    "canceled" -> t("已取消", "Cancelled")
    else -> t("失败", "Failed")
}
