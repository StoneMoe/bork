package moe.iii.bork

import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val night = darkColorScheme(
    secondaryContainer = Color(0xFF26324D), onSecondaryContainer = Color(0xFFCDDAFF),
    primary = Color(0xFF91A7E8), onPrimary = Color(0xFF10131B),
    background = Color(0xFF08090B), onBackground = Color(0xFFF0F1F3),
    surface = Color(0xFF14171B), onSurface = Color(0xFFF0F1F3),
    surfaceVariant = Color(0xFF191C21), onSurfaceVariant = Color(0xFFA2A8B5),
    outline = Color(0xFF727A89), outlineVariant = Color(0xFF292D34),
    tertiary = Color(0xFF83DFBA), error = Color(0xFFE3887B),
)
private val day = lightColorScheme(
    secondaryContainer = Color(0xFFD3DCF5), onSecondaryContainer = Color(0xFF1D325D),
    primary = Color(0xFF4963A6), onPrimary = Color.White,
    background = Color(0xFFE5E7EA), onBackground = Color(0xFF16191F),
    surface = Color(0xFFF5F6F8), onSurface = Color(0xFF16191F),
    surfaceVariant = Color(0xFFDDE1E5), onSurfaceVariant = Color(0xFF59616E),
    outline = Color(0xFF7D8593), outlineVariant = Color(0xFFCCD1DA),
    tertiary = Color(0xFF267354), error = Color(0xFFA7483F),
)

@Composable
internal fun Model.darkMode() = when (state.theme) {
    "dark" -> true
    "light" -> false
    else -> isSystemInDarkTheme()
}

@Composable
internal fun Model.warningColor() = if (darkMode()) Color(0xFFE1B867) else Color(0xFF775818)

@Composable
internal fun BorkPage(app: BorkApplication, page: Page, front: Boolean = true) {
    val model = app.model
    var inviting by remember(model.roomId) { mutableStateOf(false) }
    val invite = { inviting = true }
    val dark = model.darkMode()
    val colors = if (dark) night else day
    val gradient = if (dark) listOf(Color(0xFF07080A), Color(0xFF101216))
        else listOf(Color(0xFFEEF0F2), Color(0xFFDDE1E5))
    MaterialTheme(colorScheme = colors) {
        Surface {
            Box(Modifier.fillMaxSize().background(Brush.verticalGradient(gradient)).safeDrawingPadding()) {
                Column(Modifier.align(Alignment.TopCenter).widthIn(max = 580.dp)
                    .fillMaxSize().padding(horizontal = 16.dp)) {
                    Header(model, page, invite)
                    when (page) {
                        Page.Home -> model.state.room?.let { RoomView(app, it, invite) } ?: Lobby(app)
                        Page.Settings -> Settings(model)
                        Page.Chat -> model.roomId?.let { room ->
                            Box(Modifier.weight(1f).fillMaxWidth()) {
                                key(room, model.chatPeer) { Chat(app, room) }
                                if (front) Notice(model, Modifier.align(Alignment.TopCenter))
                            }
                        }
                    }
                }
                if (front) {
                    if (page != Page.Chat) Notice(model, Modifier.align(Alignment.BottomCenter))
                    if (inviting) InviteSheet(app) { inviting = false }
                    if (model.showingUpdate) UpdateSheet(model)
                }
            }
        }
    }
}

@Composable
private fun Notice(model: Model, modifier: Modifier) {
    val snack = remember { SnackbarHostState() }
    val code = model.notice
    LaunchedEffect(code) {
        if (code != null) {
            snack.showSnackbar(model.state.message(code), withDismissAction = true)
            model.notice = null
        }
    }
    SnackbarHost(snack, modifier.padding(8.dp))
}

@Composable
private fun Header(model: Model, page: Page, invite: () -> Unit) = with(model.state) {
    Row(Modifier.fillMaxWidth().heightIn(min = 60.dp), verticalAlignment = Alignment.CenterVertically) {
        if (page != Page.Home) {
            Action(Glyph.Back, t("返回", "Back"), onClick = model.host::back)
            if (page == Page.Chat) {
                ChatSelector(model, Modifier.weight(1f))
                Controls(model, compact = true)
            } else {
                Text(t("设置", "Settings"), Modifier.weight(1f), style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            return@Row
        }
        Text("Bork", Modifier.weight(1f).padding(start = 6.dp), maxLines = 1, fontFamily = FontFamily.Monospace,
            fontSize = 22.sp, fontWeight = FontWeight.Bold, letterSpacing = 0.6.sp)
        if (room != null) {
            if (model.showTunnelWarning) TunnelWarning(model)
            Action(Glyph.Share, t("邀请朋友加入", "Invite friends"), onClick = invite)
        }
        UpdateIndicator(model)
        Action(Glyph.Settings, t("设置", "Settings")) { model.host.open(Page.Settings) }
    }
}

@Composable
private fun TunnelWarning(model: Model) {
    var open by remember(model.roomId) { mutableStateOf(false) }
    Action(Glyph.Warning, model.tunnelTitle, MaterialTheme.colorScheme.error) { open = true }
    if (open) {
        AlertDialog(
            onDismissRequest = { open = false },
            title = { Text(model.tunnelTitle) },
            text = { Text(model.tunnelDetail) },
            confirmButton = {
                TextButton({ open = false }) { Text(model.state.t("关闭", "Close")) }
            },
            dismissButton = {
                TextButton(model::dismissTunnelWarning) { Text(model.state.t("忽略此条", "Dismiss")) }
            },
        )
    }
}

@Composable
internal fun Panel(content: @Composable ColumnScope.() -> Unit) {
    Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(14.dp)) {
        Column(content = content)
    }
}

@Composable
internal fun Label(text: String) {
    Text(text, Modifier.padding(horizontal = 4.dp, vertical = 10.dp),
        style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
internal fun MemberName.styled(): AnnotatedString {
    if (suffix.isEmpty()) return AnnotatedString(nickname)
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    return buildAnnotatedString {
        append(nickname)
        withStyle(SpanStyle(color = muted)) { append(suffix) }
    }
}
