package moe.iii.bork

import android.Manifest.permission.CAMERA
import android.content.pm.PackageManager.FEATURE_CAMERA_ANY
import android.content.pm.PackageManager.PERMISSION_GRANTED
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.LifecycleResumeEffect
import com.google.zxing.BarcodeFormat
import com.journeyapps.barcodescanner.BarcodeView
import com.journeyapps.barcodescanner.CameraPreview
import com.journeyapps.barcodescanner.DefaultDecoderFactory

private sealed interface Scan {
    data object Camera : Scan
    data object Denied : Scan
    data object Unavailable : Scan
    data object Invalid : Scan
    class Found(val name: String, val link: String) : Scan
}

@Composable
internal fun ScanButton(app: BorkApplication): Unit = with(app.model.state) {
    var state by remember { mutableStateOf<Scan?>(null) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        state = if (it) Scan.Camera else Scan.Denied
    }
    if (state == Scan.Denied) {
        LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
            if (app.checkSelfPermission(CAMERA) == PERMISSION_GRANTED) state = Scan.Camera
        }
    }
    fun finish(result: Scan) {
        // 用户关闭或识别完成后，预览销毁前仍可能收到相机错误。
        if (state == Scan.Camera) state = result
    }
    val focus = LocalFocusManager.current
    fun start() {
        focus.clearFocus()
        if (app.packageManager.hasSystemFeature(FEATURE_CAMERA_ANY)) permission.launch(CAMERA)
        else state = Scan.Unavailable
    }
    FilledTonalButton(::start, Modifier.fillMaxWidth().heightIn(min = 52.dp),
        shape = RoundedCornerShape(12.dp)) {
        Symbol(Glyph.Scan)
        Spacer(Modifier.width(8.dp))
        Text(t("扫码加入", "Scan to join"), style = MaterialTheme.typography.titleMedium)
    }
    val close = { state = null }
    when (val result = state) {
        null -> Unit
        Scan.Camera -> ScanDialog(this, close, onFailure = { finish(Scan.Unavailable) }) { link ->
            // 只有通过邀请校验的内容才会交给确认界面。
            val name = app.client.inviteName(link)
            finish(if (name == null) Scan.Invalid else Scan.Found(name, link))
        }
        is Scan.Found -> AlertDialog(onDismissRequest = close,
            title = { Text(t("加入房间？", "Join room?")) },
            text = { Text(result.name, style = MaterialTheme.typography.titleMedium) },
            confirmButton = {
                Button({
                    close()
                    app.model.send("join", result.link)
                }) { Text(t("加入房间", "Join room")) }
            },
            dismissButton = { TextButton(close) { Text(t("取消", "Cancel")) } })
        else -> ScanIssue(app, result, close, ::start)
    }
}

@Composable
private fun ScanIssue(app: BorkApplication, result: Scan, close: () -> Unit, retry: () -> Unit): Unit =
    with(app.model.state) {
        val message = when (result) {
            Scan.Denied -> t("相机未授权", "Camera access denied")
            Scan.Unavailable -> t("相机暂不可用", "Camera unavailable")
            else -> t("无效的房间邀请", "Invalid room invite")
        }
        AlertDialog(onDismissRequest = close, title = { Text(message) },
            text = { Text(t("你也可以粘贴邀请链接或邀请码加入房间。",
                "You can also join by pasting an invite link or code.")) },
            confirmButton = {
                if (result == Scan.Denied) {
                    TextButton(app::permissions) { Text(t("打开设置", "Open settings")) }
                } else if (app.packageManager.hasSystemFeature(FEATURE_CAMERA_ANY)) {
                    TextButton(retry) { Text(t("重新扫描", "Scan again")) }
                }
            },
            dismissButton = { TextButton(close) { Text(t("返回", "Back")) } })
    }

@Composable
private fun ScanDialog(strings: State, close: () -> Unit, onFailure: () -> Unit, onScan: (String) -> Unit) {
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(Modifier.fillMaxSize().background(Color.Black).safeDrawingPadding().padding(12.dp),
            horizontalAlignment = Alignment.CenterHorizontally) {
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                Text(strings.t("扫码加入", "Scan to join"), color = Color.White,
                    style = MaterialTheme.typography.titleMedium)
                Box(Modifier.align(Alignment.CenterEnd)) {
                    Action(Glyph.Close, strings.t("关闭", "Close"), Color.White, close)
                }
            }
            BoxWithConstraints(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                Box(Modifier.size(minOf(maxWidth, maxHeight, 480.dp)).clip(RoundedCornerShape(20.dp))) {
                    CameraView(onFailure, onScan)
                    ScanCorners()
                }
            }
            Text(strings.t("将房间邀请二维码放入框内", "Center the room QR code in the frame"),
                Modifier.padding(vertical = 16.dp), color = Color.White, textAlign = TextAlign.Center)
        }
    }
}

private const val SCAN_MARGIN = 0.1

@Composable
private fun CameraView(onFailure: () -> Unit, onScan: (String) -> Unit) {
    val context = LocalContext.current
    val camera = remember(context) {
        BarcodeView(context).apply {
            decoderFactory = DefaultDecoderFactory(listOf(BarcodeFormat.QR_CODE))
            marginFraction = SCAN_MARGIN
            addStateListener(object : CameraPreview.StateListener {
                override fun cameraError(error: Exception) = onFailure()
                override fun previewSized() = Unit
                override fun previewStarted() = Unit
                override fun previewStopped() = Unit
                override fun cameraClosed() = Unit
            })
        }
    }
    AndroidView({ camera }, Modifier.fillMaxSize())
    LifecycleResumeEffect(camera) {
        camera.decodeSingle { onScan(it.text) }
        camera.resume()
        onPauseOrDispose {
            camera.stopDecoding()
            camera.pause()
        }
    }
}

@Composable
private fun ScanCorners() {
    Canvas(Modifier.fillMaxSize()) {
        val margin = size.width * SCAN_MARGIN.toFloat()
        val start = Offset(margin, margin)
        val length = size.width * 0.09f
        repeat(4) { corner ->
            rotate(90f * corner) {
                drawLine(Color.White, start, start + Offset(length, 0f), 3.dp.toPx(), StrokeCap.Round)
                drawLine(Color.White, start, start + Offset(0f, length), 3.dp.toPx(), StrokeCap.Round)
            }
        }
    }
}
