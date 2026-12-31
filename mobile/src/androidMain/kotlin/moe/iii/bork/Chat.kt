package moe.iii.bork

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts.PickVisualMedia
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.rememberTransformableState
import androidx.compose.foundation.gestures.transformable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.launch
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

@Composable
internal fun ChatEntry(model: Model, draft: ChatDraft) = with(model.state) {
    val colors = MaterialTheme.colorScheme
    Surface(onClick = { model.host.open(Page.Chat) }, modifier = Modifier.padding(top = 14.dp),
        shape = RoundedCornerShape(16.dp)) {
        Row(Modifier.fillMaxWidth().padding(12.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Box(Modifier.size(40.dp).background(colors.secondaryContainer, CircleShape), Alignment.Center) {
                Symbol(Glyph.Chat, colors.primary)
            }
            Column(Modifier.weight(1f)) {
                Text(t("聊天", "Chat"), fontWeight = FontWeight.SemiBold)
                Text(model.chatPreview(draft.text.isNotBlank() || draft.photo != null),
                    color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (model.chatUnread) UnreadDot(model)
            Symbol(Glyph.Next, colors.onSurfaceVariant)
        }
    }
}

@Composable
internal fun ChatSelector(model: Model, modifier: Modifier) = with(model.state) {
    val colors = MaterialTheme.colorScheme
    val selected = model.chatPeer
    val roomLabel = t("房间聊天", "Room chat")
    var open by remember(model.roomId) { mutableStateOf(false) }
    Box(modifier) {
        Column(Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).clip(RoundedCornerShape(6.dp))
            .clickable { open = true }.padding(vertical = 2.dp),
            verticalArrangement = Arrangement.Center) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(if (selected == null) t("房间聊天", "Room") else t("私聊", "Private"), Modifier.weight(1f, fill = false),
                    style = MaterialTheme.typography.labelSmall, color = colors.primary,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                Symbol(Glyph.Expand, colors.primary, 14.dp)
                if (model.unreadElsewhere) {
                    Spacer(Modifier.width(3.dp))
                    UnreadDot(model)
                }
            }
            FlowRow(itemVerticalAlignment = Alignment.CenterVertically) {
                Text(model.chatTitle, style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                model.chatTag?.let {
                    Text(it, style = MaterialTheme.typography.labelSmall, color = colors.onSurfaceVariant, maxLines = 1)
                }
            }
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }, modifier = Modifier.width(264.dp),
            shape = RoundedCornerShape(16.dp), containerColor = colors.surface) {
            ChatChoice(model, null, AnnotatedString(roomLabel)) { open = false }
            HorizontalDivider()
            Text(t("私聊", "Private chat"), Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                style = MaterialTheme.typography.labelMedium, color = colors.onSurfaceVariant)
            val peers = model.chatPeers
            if (peers.isEmpty()) Text(t("暂无可私聊的成员", "No one available for private chat"),
                Modifier.padding(start = 16.dp, end = 16.dp, bottom = 12.dp), style = MaterialTheme.typography.bodyMedium)
            for (id in peers) key(id) { ChatChoice(model, id, model.privateName(id).styled()) { open = false } }
        }
    }
}

@Composable
private fun UnreadDot(model: Model) {
    Badge(Modifier.size(8.dp).semantics { contentDescription = model.state.t("有新消息", "New messages") },
        containerColor = MaterialTheme.colorScheme.primary)
}

@Composable
private fun ChatChoice(model: Model, id: String?, name: AnnotatedString, close: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    DropdownMenuItem(text = {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(name, Modifier.weight(1f), maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (id != null && model.leftRoom(id)) Text(model.state.t("已离开", "Left"),
                style = MaterialTheme.typography.labelSmall, color = colors.onSurfaceVariant)
            if (model.unread(id)) UnreadDot(model)
            if (model.chatPeer == id) Symbol(Glyph.Check, colors.primary, 18.dp)
        }
    }, onClick = { close(); model.selectChat(id) })
}

@Composable
internal fun Chat(app: BorkApplication, room: String) {
    val model = app.model
    val list = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val latest = model.chat.lastOrNull()
    val focused = LocalWindowInfo.current.isWindowFocused
    var opened by remember { mutableStateOf<ChatMessage?>(null) }
    // 反向布局让键盘升起时最近的一条仍靠近输入框。翻阅历史时保留当前消息的位置。
    var follow by remember { mutableStateOf(true) }
    LaunchedEffect(list.isScrollInProgress) { follow = !list.isScrollInProgress && !list.canScrollBackward }
    LaunchedEffect(latest?.id) {
        if (latest != null && (follow || latest.author == room)) list.scrollToItem(0)
    }
    LaunchedEffect(latest?.id, list.canScrollBackward, focused, opened) {
        if (latest != null && focused && !list.canScrollBackward && opened == null) model.readChat(latest.id)
    }
    Column(Modifier.fillMaxSize().imePadding()) {
        Box(Modifier.weight(1f).fillMaxWidth()) {
            if (latest == null) ChatHint(model, empty = true)
            else LazyColumn(Modifier.fillMaxSize(), state = list, reverseLayout = true,
                contentPadding = PaddingValues(vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp, Alignment.Bottom)) {
                val history = model.chat.asReversed()
                itemsIndexed(history, key = { _, message -> message.id }) { index, message ->
                    val previous = history.getOrNull(index + 1)
                    Bubble(app, message, message.author == room, message.startsGroup(previous)) { opened = message }
                }
                if (model.chatPeer == null) item { ChatHint(model, empty = false) }
            }
            if (list.canScrollBackward) {
                BadgedBox(modifier = Modifier.align(Alignment.BottomEnd).padding(12.dp),
                    badge = { if (model.unread(model.chatPeer)) Badge() }) {
                    Surface(shape = CircleShape, shadowElevation = 3.dp) {
                        Action(Glyph.Down, model.state.t("最新消息", "Latest messages")) {
                            scope.launch { list.animateScrollToItem(0) }
                        }
                    }
                }
            }
        }
        model.privateChatWarning?.let {
            Text(it, Modifier.padding(horizontal = 6.dp, vertical = 3.dp),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        ChatInput(app, room)
    }
    opened?.let { message ->
        PhotoViewer(model, { opened = null }) { PhotoContent(app, message, full = true, it) }
    }
}

@Composable
private fun ChatHint(model: Model, empty: Boolean) {
    val colors = MaterialTheme.colorScheme
    Column(if (empty) Modifier.fillMaxSize() else Modifier.fillMaxWidth(),
        horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center) {
        if (empty) {
            Box(Modifier.size(56.dp).background(colors.secondaryContainer, CircleShape), Alignment.Center) {
                Symbol(Glyph.Chat, colors.primary)
            }
            Text(model.state.t("还没有消息", "No messages yet"), Modifier.padding(top = 12.dp),
                style = MaterialTheme.typography.titleMedium)
        }
        Text(model.chatNote, Modifier.widthIn(max = 340.dp).padding(12.dp), textAlign = TextAlign.Center,
            color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
    }
}

private val timeFormat = DateTimeFormatter.ofPattern("HH:mm")

@Composable
private fun Bubble(
    app: BorkApplication,
    message: ChatMessage,
    mine: Boolean,
    first: Boolean,
    open: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val file = app.model.chatFile(message)
    val time = remember(message.sentAt) { timeFormat.format(Instant.ofEpochMilli(message.sentAt).atZone(ZoneId.systemDefault())) }
    val tail = 5.dp
    val corner = 18.dp
    val gap = if (file == null) 42.dp else 10.dp
    val sender = if (!mine && first && message.peer == null) app.model.senderName(message) else null
    val width = if (message.hasPhoto) {
        Modifier.widthIn(max = 308.dp).fillMaxWidth()
    } else {
        Modifier.widthIn(max = 422.dp).width(IntrinsicSize.Max)
    }
    Row(Modifier.fillMaxWidth().padding(start = if (mine) gap else 0.dp, end = if (mine) 0.dp else gap),
        horizontalArrangement = if (mine) Arrangement.End else Arrangement.Start) {
        Surface(shape = RoundedCornerShape(corner, corner, if (mine) tail else corner, if (mine) corner else tail),
            color = if (mine) colors.secondaryContainer else colors.surface,
            contentColor = if (mine) colors.onSecondaryContainer else colors.onSurface) {
            if (file != null) FileBubble(app.model, file, sender, time)
            else Column(width.padding(4.dp)) {
                if (sender != null) BubbleSender(sender)
                if (message.hasPhoto) BubblePhoto(app, message, time, open)
                if (message.text.isNotEmpty()) BubbleLine(message.text, time)
            }
        }
    }
}

@Composable
internal fun BubbleSender(name: MemberName) {
    Text(name.styled(), Modifier.padding(start = 9.dp, end = 9.dp, top = 3.dp, bottom = 2.dp),
        color = MaterialTheme.colorScheme.primary, fontWeight = FontWeight.SemiBold,
        style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
}

@Composable
private fun BubbleLine(text: String, time: String) {
    Row(Modifier.fillMaxWidth().padding(end = 9.dp, bottom = 4.dp), verticalAlignment = Alignment.Bottom) {
        SelectionContainer(Modifier.weight(1f).padding(start = 9.dp, end = 10.dp, top = 4.dp)) {
            Text(text, style = MaterialTheme.typography.bodyLarge)
        }
        MessageTime(time)
    }
}

@Composable
internal fun MessageTime(time: String) {
    Text(time, color = LocalContentColor.current.copy(alpha = .70f),
        style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"),
        maxLines = 1, softWrap = false)
}

@Composable
private fun BubblePhoto(app: BorkApplication, message: ChatMessage, time: String, open: () -> Unit) {
    val ratio = (message.width.toFloat() / message.height).coerceIn(.72f, 2.2f)
    Box(Modifier.fillMaxWidth().aspectRatio(ratio)
        .clip(RoundedCornerShape(14.dp)).background(MaterialTheme.colorScheme.surfaceVariant)) {
        PhotoContent(app, message, full = false, Modifier.clickable(enabled = message.ready, onClick = open))
        if (message.text.isEmpty()) Text(time, Modifier.align(Alignment.BottomEnd).padding(6.dp)
            .background(Color.Black.copy(alpha = .58f), CircleShape).padding(horizontal = 7.dp, vertical = 2.dp),
            color = Color.White, style = MaterialTheme.typography.labelSmall)
    }
}

@Composable
private fun PhotoContent(app: BorkApplication, message: ChatMessage, full: Boolean, modifier: Modifier) {
    var bitmap by remember(message.id) { mutableStateOf<ImageBitmap?>(null) }
    var failed by remember(message.id) { mutableStateOf(false) }
    LaunchedEffect(message.id, message.ready) {
        if (message.ready) {
            bitmap = app.client.loadChatPhoto(message, full)
            failed = bitmap == null
        }
    }
    with(app.model.state) {
        val picture = bitmap
        if (picture == null) {
            Box(modifier.fillMaxSize(), Alignment.Center) {
                Text(app.model.photoStatus(message.ready, failed),
                    color = if (full) Color.White else MaterialTheme.colorScheme.onSurfaceVariant,
                    style = MaterialTheme.typography.bodySmall)
            }
        } else {
            Image(picture, t("图片", "Photo"), modifier.fillMaxSize(),
                contentScale = if (full) ContentScale.Fit else ContentScale.Crop)
        }
    }
}

@Composable
private fun PhotoViewer(model: Model, close: () -> Unit, picture: @Composable (Modifier) -> Unit) {
    Dialog(close, DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        BoxWithConstraints(Modifier.fillMaxSize().background(Color.Black)) {
            var zoom by remember { mutableFloatStateOf(1f) }
            var offset by remember { mutableStateOf(Offset.Zero) }
            val transform = rememberTransformableState { scale, pan, _ ->
                zoom = (zoom * scale).coerceIn(1f, 5f)
                val x = constraints.maxWidth * (zoom - 1f) / 2
                val y = constraints.maxHeight * (zoom - 1f) / 2
                offset = Offset((offset.x + pan.x).coerceIn(-x, x), (offset.y + pan.y).coerceIn(-y, y))
            }
            picture(Modifier.transformable(transform).graphicsLayer {
                scaleX = zoom
                scaleY = zoom
                translationX = offset.x
                translationY = offset.y
            })
            Box(Modifier.align(Alignment.TopEnd).safeDrawingPadding().padding(10.dp)
                .background(Color.Black.copy(alpha = .5f), CircleShape)) {
                Action(Glyph.Close, model.state.t("关闭", "Close"), Color.White, close)
            }
        }
    }
}

internal class ChatDraft(val peer: String? = null) {
    var text by mutableStateOf("")
    var photo by mutableStateOf<ChatPhoto?>(null)
    var sending by mutableStateOf(false)
}

@Composable
private fun ChatInput(app: BorkApplication, room: String) = with(app.model.state) {
    val colors = MaterialTheme.colorScheme
    val scope = rememberCoroutineScope()
    val draft = app.chatDraft
    var preparing by remember { mutableStateOf(false) }
    val busy = preparing || draft.sending
    val pick = rememberLauncherForActivityResult(PickVisualMedia()) { uri ->
        if (uri != null) scope.launch {
            preparing = true
            val prepared = app.contentResolver.prepareChatPhoto(uri)
            if (prepared == null) app.model.notifyUser("chatPhoto") else draft.photo = prepared
            preparing = false
        }
    }
    val remaining = remember(draft.text) { app.model.chatRemaining(draft.text) }
    val available = !busy && app.model.privateChatWarning == null
    val enabled = available && remaining >= 0 && (draft.text.isNotBlank() || draft.photo != null)
    BoxWithConstraints(Modifier.fillMaxWidth().padding(vertical = 8.dp)) {
        val compact = maxHeight < 220.dp
        Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(Modifier.weight(1f).background(colors.surface, RoundedCornerShape(24.dp)),
                verticalAlignment = Alignment.CenterVertically) {
                val photo = draft.photo
                if (photo == null) {
                    Attachments(app.model, available) {
                        pick.launch(PickVisualMediaRequest(PickVisualMedia.ImageOnly))
                    }
                } else {
                    DraftPhoto(app.model, photo)
                    IconButton({ draft.photo = null }, enabled = !busy, modifier = Modifier.semantics {
                        contentDescription = t("移除图片", "Remove photo")
                    }) { Symbol(Glyph.Close) }
                }
                val placeholder = if (photo == null) t("输入消息", "Message") else t("添加说明", "Add a caption")
                MessageField(draft, compact, remaining, placeholder)
            }
            FilledIconButton({ app.sendChat(room, draft) }, enabled = enabled,
                modifier = Modifier.size(48.dp).semantics { contentDescription = t("发送", "Send") }) {
                if (busy) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp) else Symbol(Glyph.Send)
            }
        }
    }
}

@Composable
private fun DraftPhoto(model: Model, photo: ChatPhoto) {
    var opened by remember(photo) { mutableStateOf(false) }
    val label = model.state.t("预览待发送图片", "Preview photo")
    Box(Modifier.padding(start = 6.dp).size(52.dp, 48.dp).clip(RoundedCornerShape(8.dp))
        .clickable { opened = true }, contentAlignment = Alignment.Center) {
        Image(photo.preview, label, Modifier.heightIn(max = 40.dp).clip(RoundedCornerShape(6.dp)))
    }
    if (opened) PhotoViewer(model, { opened = false }) { modifier ->
        val full by produceState(photo.preview, photo) { value = photo.openPreview() }
        Image(full, label, modifier.fillMaxSize(), contentScale = ContentScale.Fit)
    }
}

@Composable
private fun RowScope.MessageField(draft: ChatDraft, compact: Boolean, remaining: Int, placeholder: String) {
    val colors = MaterialTheme.colorScheme
    val style = MaterialTheme.typography.bodyLarge
    BasicTextField(draft.text, { draft.text = it }, Modifier.weight(1f).padding(end = 12.dp),
        maxLines = if (compact) 2 else 5, cursorBrush = SolidColor(colors.primary),
        textStyle = style.copy(color = colors.onSurface)) { field ->
        Box(Modifier.heightIn(min = 48.dp).padding(vertical = 10.dp), contentAlignment = Alignment.CenterStart) {
            if (draft.text.isEmpty()) Text(placeholder, style = style, color = colors.onSurfaceVariant,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            field()
        }
    }
    if (remaining <= 100) Text(remaining.toString(), Modifier.padding(end = 12.dp),
        color = if (remaining < 0) colors.error else colors.onSurfaceVariant,
        style = MaterialTheme.typography.labelMedium)
}
