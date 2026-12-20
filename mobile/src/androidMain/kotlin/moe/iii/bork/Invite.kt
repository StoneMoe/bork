package moe.iii.bork

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.graphics.Bitmap
import android.os.PersistableBundle
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlin.math.sqrt

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun InviteSheet(app: BorkApplication, close: () -> Unit): Unit = with(app.model.state) {
    val active = room ?: return@with
    // 只在用户打开面板时取邀请。链接和二维码不进可恢复的界面状态。
    val link = remember(active.id) { app.client.shareInvite() }
    if (link == null) {
        LaunchedEffect(Unit) {
            close()
            app.model.notifyUser("unavailable")
        }
        return@with
    }
    val modules = remember(link) { app.client.inviteQr(link) }
    val colors = MaterialTheme.colorScheme
    ModalBottomSheet(onDismissRequest = close, containerColor = colors.surface,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())
            .padding(horizontal = 20.dp).padding(bottom = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Box(Modifier.fillMaxWidth().heightIn(min = 48.dp), contentAlignment = Alignment.Center) {
                Text(active.name, Modifier.padding(horizontal = 48.dp),
                    style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold,
                    maxLines = 2, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center)
                Box(Modifier.align(Alignment.TopEnd)) {
                    Action(Glyph.Close, t("关闭", "Close"), onClick = close)
                }
            }
            if (modules.isNotEmpty()) {
                InviteCode(modules, app.model.darkMode(), t("房间邀请二维码", "Room invite QR code"))
                Text(t("用 Bork 扫码加入", "Scan with Bork to join"),
                    style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
            }
            InviteActions(app, link)
            Text(t("请只与信任的人分享邀请", "Only share this invite with people you trust."),
                color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodySmall,
                textAlign = TextAlign.Center)
        }
    }
}

@Composable
private fun InviteCode(modules: ByteArray, dark: Boolean, description: String) {
    val ink = if (dark) Color(0xFF141D36) else Color.Black
    val paper = if (dark) Color(0xFF97A8CF) else Color.White
    val image = remember(modules, dark) {
        val edge = sqrt(modules.size.toDouble()).toInt()
        val foreground = ink.toArgb()
        val background = paper.toArgb()
        val pixels = IntArray(modules.size) {
            if (modules[it].toInt() == 0) foreground else background
        }
        Bitmap.createBitmap(pixels, edge, edge, Bitmap.Config.ARGB_8888).asImageBitmap()
    }
    Surface(shape = RoundedCornerShape(18.dp), color = paper) {
        Canvas(Modifier.widthIn(max = 256.dp).fillMaxWidth().aspectRatio(1f).padding(6.dp)
            .semantics { contentDescription = description }) {
            // Rust 已包含留白。每格使用整数个物理像素，避免缩放模糊边缘。
            val side = size.minDimension.toInt() / image.width * image.width
            val offset = (size.minDimension.toInt() - side) / 2
            drawImage(image, dstOffset = IntOffset(offset, offset), dstSize = IntSize(side, side),
                filterQuality = FilterQuality.None)
        }
    }
}

@Composable
private fun InviteActions(app: BorkApplication, link: String): Unit = with(app.model.state) {
    var copied by remember(link) { mutableStateOf(false) }
    LaunchedEffect(copied) { if (copied) { delay(2000); copied = false } }
    Row(Modifier.widthIn(max = 420.dp).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Button({
            val clip = ClipData.newPlainText("Bork", link)
            clip.description.extras = PersistableBundle().apply {
                putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true)
            }
            app.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
            copied = true
        }, Modifier.weight(1f).heightIn(min = 50.dp)) {
            Symbol(if (copied) Glyph.Check else Glyph.Copy)
            Spacer(Modifier.width(8.dp))
            Text(if (copied) t("链接已复制", "Link copied") else t("复制邀请链接", "Copy invite link"),
                fontWeight = FontWeight.Normal)
        }
        FilledTonalIconButton({ app.shareInvite(link) }, Modifier.size(50.dp).semantics {
            contentDescription = t("分享邀请", "Share invite")
        }) {
            Symbol(Glyph.Share)
        }
    }
}
