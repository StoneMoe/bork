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
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@Composable
internal fun ColumnScope.RoomView(app: BorkApplication, room: Room, invite: () -> Unit) = with(app.model.state) {
    val model = app.model
    LazyColumn(Modifier.weight(1f).fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp),
        contentPadding = PaddingValues(vertical = 12.dp)) {
        item {
            Text(room.name, Modifier.padding(horizontal = 6.dp), style = MaterialTheme.typography.headlineSmall,
                fontWeight = FontWeight.SemiBold, maxLines = 3,
                overflow = TextOverflow.Ellipsis)
            ChatEntry(model, app.chatDraft)
            Label(t("房间成员", "Members") + "  " + (room.members.size + 1))
            Person(model, null)
        }
        items(room.members, key = { it.id }) { Person(model, it) }
        if (room.members.isEmpty()) item {
            TextButton(invite, Modifier.fillMaxWidth()) {
                Symbol(Glyph.Share)
                Spacer(Modifier.width(8.dp))
                Text(t("邀请朋友加入", "Invite friends"))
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
    val connection = model.memberConnection(peer)
    val active = peer?.connected ?: true
    val speaking = active && (peer?.speaking ?: audio.speaking)
    val colors = MaterialTheme.colorScheme
    val name = peer?.let(model::memberName) ?: MemberName(nickname.ifBlank { t("我", "Me") })
    Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(14.dp),
        border = BorderStroke(1.dp, if (speaking) colors.tertiary else colors.outlineVariant)) {
        Row(Modifier.padding(start = 14.dp, end = 6.dp, top = 10.dp, bottom = 10.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(9.dp).background(if (speaking) colors.tertiary else colors.outline, CircleShape))
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f).padding(end = 8.dp)) {
                Text(name.styled(), maxLines = 1, overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Medium)
                Text(connection.text, Modifier.clearAndSetSemantics { contentDescription = connection.spoken },
                    style = MaterialTheme.typography.labelSmall,
                    color = if (connection.warning) model.warningColor() else colors.onSurfaceVariant)
            }
            if (!active) return@Row
            if (peer?.muted ?: muted) Symbol(Glyph.MicOff, colors.error)
            if (peer?.playbackMuted ?: playbackMuted) Symbol(Glyph.Silent, colors.error)
            if (peer?.screen != null) {
                Action(Glyph.Screen, t("观看共享", "Watch screen"), colors.primary) {
                    model.host.watch(peer.id)
                }
            } else Spacer(Modifier.width(10.dp))
        }
    }
}

@Composable
internal fun Controls(model: Model, compact: Boolean = false) = with(model.state) {
    val colors = MaterialTheme.colorScheme
    Row(if (compact) Modifier else Modifier.fillMaxWidth().padding(vertical = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(if (compact) 4.dp else 18.dp, Alignment.CenterHorizontally)) {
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
