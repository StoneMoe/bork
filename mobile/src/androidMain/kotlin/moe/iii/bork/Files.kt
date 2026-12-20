package moe.iii.bork

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@Composable
internal fun Files(model: Model) = with(model.state) {
    val files = room?.files.orEmpty()
    if (files.isEmpty()) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            Label(t("暂无文件传输", "No transfers yet"))
        }
        return@with
    }
    val incoming = model.incomingFiles.size
    Column(Modifier.fillMaxSize()) {
        LazyColumn(Modifier.weight(1f).fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp),
            contentPadding = PaddingValues(vertical = 12.dp)) {
            items(files.asReversed(), key = { it.id }) { file ->
                TransferCard(model, file, selectable = incoming > 1 && file.incoming)
            }
        }
        if (incoming > 1) ReceiveBar(model, incoming)
    }
}

@Composable
private fun ReceiveBar(model: Model, incoming: Int) = with(model.state) {
    val count = model.selectedFiles.size
    val all = count == incoming
    val action = if (all) t("全部接收", "Accept all") else t("接收所选", "Accept selected")
    HorizontalDivider()
    Row(Modifier.fillMaxWidth().padding(vertical = 10.dp), horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically) {
        TextButton({ model.selectAllFiles(!all) }) {
            Text(if (all) t("取消全选", "Deselect all") else t("全选", "Select all"))
        }
        Button(model::saveSelected, Modifier.weight(1f).heightIn(min = 48.dp), enabled = count > 0) {
            Text("$action ($count) · ${model.selectedSize}")
        }
    }
}

@Composable
private fun TransferCard(model: Model, file: Transfer, selectable: Boolean) = with(model.state) {
    val name = model.fileName(file)
    val checked = selectable && model.isSelected(file.id)
    val peer = room?.members?.find { it.id == file.peer }?.nickname?.ifBlank { null } ?: file.peer.take(8)
    val who = if (file.outgoing) t("发给 $peer", "To $peer") else t("来自 $peer", "From $peer")
    val toggle = if (selectable) Modifier.toggleable(checked, role = Role.Checkbox) {
        model.toggleFile(file.id)
    } else Modifier
    Panel {
        Row(toggle.fillMaxWidth().padding(start = 14.dp, top = 12.dp, end = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically) {
            FileType(name)
            Column(Modifier.weight(1f).padding(horizontal = 12.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(name, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold,
                    maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
                Text("$who  ·  ${file.sizeText}", color = MaterialTheme.colorScheme.onSurfaceVariant,
                    style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            when {
                selectable -> Checkbox(checked, onCheckedChange = null, modifier = Modifier.padding(horizontal = 14.dp))
                model.canDismiss(file) -> Action(Glyph.Close, t("移除记录", "Dismiss")) { model.send("dismiss", file.id) }
                !file.incoming && !file.terminal ->
                    Action(Glyph.Close, t("取消传输", "Cancel transfer")) { model.send("cancel", file.id) }
            }
        }
        if (file.incoming) ReceiveActions(model, file, selectable)
        else TransferStatus(model, file)
    }
}

@Composable
private fun FileType(name: String) {
    val ext = name.substringAfterLast('.', "").uppercase()
    val colors = MaterialTheme.colorScheme
    val ink = when (ext) {
        "WAV", "MP3", "FLAC", "PNG", "JPG" -> colors.tertiary
        "PDF" -> colors.error
        else -> colors.primary
    }
    Box(Modifier.size(42.dp).background(ink.copy(alpha = .11f), RoundedCornerShape(10.dp)),
        contentAlignment = Alignment.Center) {
        if (ext.length in 1..4 && ext.all { it in 'A'..'Z' || it in '0'..'9' }) {
            Text(ext, color = ink, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold, maxLines = 1)
        } else Symbol(Glyph.Attach, ink)
    }
}

@Composable
private fun ReceiveActions(model: Model, file: Transfer, selectable: Boolean) = with(model.state) {
    Row(Modifier.fillMaxWidth().padding(end = 14.dp, bottom = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End)) {
        TextButton({ model.send("reject", file.id) }) {
            Text(t("拒绝", "Decline"), color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        val save = { model.saveFile(file) }
        if (selectable) FilledTonalButton(save) { Text(t("另存为", "Save as")) }
        else Button(save) { Text(t("接收", "Accept")) }
    }
}

@Composable
private fun TransferStatus(model: Model, file: Transfer) = with(model.state) {
    val colors = MaterialTheme.colorScheme
    val retry = model.canRetry(file)
    val ink = when {
        retry || file.status == "failed" -> colors.error
        file.status == "completed" && model.canDismiss(file) -> colors.tertiary
        file.terminal -> colors.onSurfaceVariant
        else -> colors.primary
    }
    // 普通状态与文件名左对齐。重试操作需要额外宽度，单独占一行。
    Column(Modifier.fillMaxWidth().padding(start = if (retry) 14.dp else 68.dp, end = 18.dp, bottom = 12.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(model.transferStatusText(file), Modifier.weight(1f), color = ink,
                style = MaterialTheme.typography.labelMedium)
            if (retry) TextButton({ model.saveFile(file) }) {
                Text(t("重新选择目录", "Choose another folder"))
            }
            if (file.showProgress) Text(file.percent, color = ink, style = MaterialTheme.typography.labelMedium)
        }
        if (file.showProgress) {
            Spacer(Modifier.height(6.dp))
            LinearProgressIndicator(progress = { file.progress }, modifier = Modifier.fillMaxWidth(),
                trackColor = ink.copy(alpha = .14f))
        }
    }
}
