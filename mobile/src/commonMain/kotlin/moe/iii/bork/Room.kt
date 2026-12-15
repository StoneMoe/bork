package moe.iii.bork

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp

@Composable
internal fun ColumnScope.RoomView(model: Model, room: Room) = with(model.state) {
    LazyColumn(Modifier.weight(1f).fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp),
        contentPadding = PaddingValues(vertical = 12.dp)) {
        item {
            Text(room.name, Modifier.padding(horizontal = 6.dp), style = MaterialTheme.typography.headlineSmall,
                fontWeight = FontWeight.SemiBold, maxLines = 3,
                overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            Label(t("房间成员", "Members") + "  " + (room.members.size + 1))
            Person(model, null)
        }
        items(room.members, key = { it.id }) { Person(model, it) }
        if (room.members.isEmpty()) item {
            TextButton(model.host::share, Modifier.fillMaxWidth()) {
                Symbol(Glyph.Share)
                Spacer(Modifier.width(8.dp))
                Text(t("邀请朋友加入", "Invite friends"))
            }
        }
        if (Export.Retry in model.exports.values) item {
            OutlinedButton({ model.host.open(Page.Files) }, Modifier.fillMaxWidth()) {
                Text(t("文件保存失败，重新选择目录", "Save failed. Choose another folder"))
            }
        } else if (room.files.any { it.incoming }) item {
            OutlinedButton({ model.host.open(Page.Files) }, Modifier.fillMaxWidth()) {
                Text(t("查看待接收文件", "View incoming files"))
            }
        }
        if (model.denied) item {
            TextButton(model.host::permissions, Modifier.fillMaxWidth()) {
                Text(t("麦克风未授权，打开系统设置", "Microphone access denied. Open settings"))
            }
        }
        if (issue != null) item {
            TextButton({ model.host.open(Page.Settings) }, Modifier.fillMaxWidth()) {
                Text(message(issue))
            }
        }
    }
    Controls(model)
}

@Composable
private fun Person(model: Model, peer: Member?) = with(model.state) {
    val speaking = peer?.speaking ?: audio.speaking
    val micOff = peer?.muted ?: muted
    val silent = peer?.playbackMuted ?: playbackMuted
    val colors = MaterialTheme.colorScheme
    val name = peer?.nickname?.ifBlank { peer.id.take(8) } ?: nickname.ifBlank { t("我", "Me") }
    Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(14.dp),
        border = BorderStroke(1.dp, if (speaking) colors.tertiary else colors.outlineVariant)) {
        Row(Modifier.padding(start = 14.dp, end = 6.dp, top = 10.dp, bottom = 10.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(9.dp).background(if (speaking) colors.tertiary else colors.outline, CircleShape))
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Line(name)
                val label = when {
                    peer == null -> t("本机", "You")
                    peer.direct -> t("直连", "Direct")
                    else -> t("经其他成员转发", "Via a peer")
                }
                val latency = peer?.latency?.let { " · $it ms" }.orEmpty()
                Text(label + latency, style = MaterialTheme.typography.labelSmall, color = colors.onSurfaceVariant)
            }
            if (micOff) Symbol(Glyph.MicOff, colors.error)
            if (silent) Symbol(Glyph.Silent, colors.error)
            if (peer == null) Spacer(Modifier.width(10.dp)) else {
                if (peer.screen != null) Action(Glyph.Screen, t("观看共享", "Watch screen"), colors.primary) {
                    model.host.watch(peer.id)
                }
                Action(Glyph.Attach, t("发送文件给", "Send file to") + " " + name) { model.host.sendFile(peer.id) }
            }
        }
    }
}

@Composable
private fun Controls(model: Model) = with(model.state) {
    val colors = MaterialTheme.colorScheme
    Row(Modifier.fillMaxWidth().padding(vertical = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(18.dp, Alignment.CenterHorizontally)) {
        Surface(shape = CircleShape, color = if (muted) colors.error.copy(alpha = .13f) else colors.surface) {
            Action(if (muted) Glyph.MicOff else Glyph.Mic,
                if (muted) t("开启麦克风", "Unmute") else t("关闭麦克风", "Mute"),
                if (muted) colors.error else colors.onSurface) {
                if (muted) model.host.microphone() else model.set("mute", true)
            }
        }
        Surface(shape = CircleShape, color = if (playbackMuted) colors.error.copy(alpha = .13f) else colors.surface) {
            Action(if (playbackMuted) Glyph.Silent else Glyph.Speaker,
                if (playbackMuted) t("开启扬声器", "Enable sound") else t("静音扬声器", "Mute sound"),
                if (playbackMuted) colors.error else colors.onSurface) { model.set("playbackMute", !playbackMuted) }
        }
        Surface(shape = CircleShape, color = colors.error) {
            Action(Glyph.Leave, t("离开房间", "Leave room"), colors.background, model::leave)
        }
    }
}
