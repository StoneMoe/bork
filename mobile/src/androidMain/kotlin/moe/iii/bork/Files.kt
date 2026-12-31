package moe.iii.bork

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
internal fun Attachments(model: Model, enabled: Boolean, pickPhoto: () -> Unit) = with(model.state) {
    var open by remember(enabled) { mutableStateOf(false) }
    Box {
        IconButton({ open = true }, enabled = enabled, modifier = Modifier.semantics {
            contentDescription = t("添加附件", "Attach")
        }) { Symbol(Glyph.Attach, if (enabled) MaterialTheme.colorScheme.primary else LocalContentColor.current) }
        DropdownMenu(expanded = open, onDismissRequest = { open = false },
            shape = RoundedCornerShape(16.dp), containerColor = MaterialTheme.colorScheme.surface) {
            DropdownMenuItem(text = { Text(t("发送图片", "Send photo")) }, leadingIcon = { Symbol(Glyph.Photo) },
                onClick = { open = false; pickPhoto() })
            DropdownMenuItem(text = { Text(t("发送文件", "Send files")) }, leadingIcon = { Symbol(Glyph.Document) },
                onClick = { open = false; model.sendFile() })
        }
    }
}

@Composable
internal fun FileBubble(model: Model, file: Transfer, sender: MemberName?, time: String) = with(model.state) {
    val action = model.fileAction(file)
    var open by remember(model.roomId, file.id, action) { mutableStateOf(false) }
    val label = when (action) {
        FileAction.Download -> t("下载", "Download")
        FileAction.Retry -> t("重试", "Retry")
        FileAction.Reveal -> t("打开所在文件夹", "Show in folder")
        FileAction.None -> null
        else -> t("文件操作", "File options")
    }
    val tap = if (label == null) Modifier else Modifier.clickable(role = Role.Button, onClickLabel = label) {
        when (action) {
            FileAction.Download, FileAction.Retry -> model.saveFile(file)
            FileAction.Reveal -> model.showSavedFile(file)
            else -> open = true
        }
    }
    Box {
        Column(Modifier.widthIn(max = 308.dp).width(IntrinsicSize.Max).then(tap).padding(4.dp)) {
            if (sender != null) BubbleSender(sender)
            FileSummary(model, file, time)
        }
        if (open) FileMenu(model, file, action) { open = false }
    }
}

@Composable
private fun FileSummary(model: Model, file: Transfer, time: String) {
    val colors = MaterialTheme.colorScheme
    Row(Modifier.fillMaxWidth().padding(start = 5.dp, end = 9.dp, top = 4.dp, bottom = 5.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
        if (file.showProgress) {
            Box(Modifier.size(28.dp), Alignment.Center) {
                CircularProgressIndicator(progress = { file.progress }, modifier = Modifier.size(21.dp), strokeWidth = 2.dp)
            }
        } else Symbol(Glyph.Document, colors.primary, 28.dp)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            FileName(model.fileName(file), Modifier.fillMaxWidth())
            Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                val ink = when {
                    model.showFileError(file) -> colors.error
                    file.incoming && !model.senderOffline(file) -> colors.primary
                    else -> LocalContentColor.current.copy(alpha = .75f)
                }
                Text(model.fileDetails(file), Modifier.weight(1f), style = MaterialTheme.typography.labelSmall,
                    color = ink, letterSpacing = 0.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
                MessageTime(time)
            }
        }
    }
}

// 单独排末尾编号和扩展名。有些渲染器会把中间省略退化成末尾省略。
@Composable
private fun FileName(name: String, modifier: Modifier) {
    val dot = name.lastIndexOf('.')
    val stemEnd = if (dot > 0 && name.length - dot in 2..11) dot else name.length
    val split = if (stemEnd > 6) Character.offsetByCodePoints(name, stemEnd, -3) else stemEnd
    val style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold)
    Row(modifier.clearAndSetSemantics { contentDescription = name }) {
        Text(name.take(split), Modifier.weight(1f, fill = false), style = style, maxLines = 1,
            softWrap = false, overflow = TextOverflow.Ellipsis)
        if (split < name.length) Text(name.substring(split), style = style, maxLines = 1, softWrap = false)
    }
}

@Composable
private fun FileMenu(model: Model, file: Transfer, action: FileAction, close: () -> Unit) = with(model.state) {
    DropdownMenu(expanded = true, onDismissRequest = close,
        shape = RoundedCornerShape(14.dp), containerColor = MaterialTheme.colorScheme.surfaceVariant,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)) {
        if (action == FileAction.Decide) {
            DropdownMenuItem(text = { Text(t("接收…", "Accept…")) }, leadingIcon = { Symbol(Glyph.Download) },
                enabled = !model.senderOffline(file), onClick = { close(); model.saveFile(file) })
            DropdownMenuItem(text = { Text(t("拒绝", "Decline")) }, leadingIcon = { Symbol(Glyph.Close) },
                onClick = { close(); model.send("reject", file.id) })
        } else {
            val label = when (action) {
                FileAction.CancelSend -> t("取消发送", "Cancel sending")
                FileAction.CancelDownload -> t("取消下载", "Cancel download")
                else -> return@DropdownMenu
            }
            DropdownMenuItem(text = { Text(label) }, leadingIcon = { Symbol(Glyph.Stop) },
                onClick = { close(); model.send("cancel", file.id) })
        }
    }
}
