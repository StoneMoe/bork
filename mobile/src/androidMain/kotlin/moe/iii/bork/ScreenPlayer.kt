package moe.iii.bork

import android.media.MediaCodec
import android.media.MediaFormat
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import kotlinx.coroutines.*
import moe.iii.bork.bindings.Frame

@Composable
internal fun ScreenPlayer(app: BorkApplication, peer: String) {
    var surface by remember { mutableStateOf<Surface?>(null) }
    var ratio by remember { mutableFloatStateOf(16f / 9f) }
    Box(Modifier.fillMaxSize().background(Color.Black).safeDrawingPadding()) {
        AndroidView(modifier = Modifier.align(Alignment.Center).aspectRatio(ratio), factory = { context ->
            SurfaceView(context).apply {
                keepScreenOn = true
                holder.addCallback(object : SurfaceHolder.Callback {
                    override fun surfaceCreated(holder: SurfaceHolder) { surface = holder.surface }
                    override fun surfaceDestroyed(holder: SurfaceHolder) { surface = null }
                    override fun surfaceChanged(holder: SurfaceHolder, format: Int, w: Int, h: Int) = Unit
                })
            }
        })
        app.model.screenPauseMessage(peer)?.let { message ->
            Text(message, color = Color.White, modifier = Modifier.align(Alignment.Center)
                .background(Color.Black.copy(alpha = 0.7f)).padding(12.dp))
        }
        Action(Glyph.Close, app.model.state.t("关闭画面", "Close screen"), Color.White) { app.video = null }
    }
    LaunchedEffect(surface, peer) {
        val target = surface ?: return@LaunchedEffect
        try {
            withContext(Dispatchers.IO) {
                app.client.watchVideo(peer).use { video ->
                    val decoder = Player(target)
                    try {
                        while (isActive && target.isValid) {
                            val frame = video.nextFrame(30u)
                            if (frame != null) {
                                ratio = frame.width.toFloat() / frame.height.toFloat()
                                decoder.push(frame)
                            }
                            decoder.display()
                        }
                    } finally {
                        decoder.release()
                    }
                }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            if (target.isValid) {
                app.model.notifyUser("video")
                app.video = null
            }
        }
    }
}

private class Player(private val target: Surface) {
    private val info = MediaCodec.BufferInfo()
    private var codec: MediaCodec? = null
    private var next: UInt? = null
    private var width = 0
    private var height = 0

    fun release() {
        codec?.release()
        codec = null
    }

    fun push(frame: Frame) {
        // 输入队列满或丢帧后要等带 SPS、PPS 的下一个关键帧，再启动新解码器。
        if (frame.unit != next || width != frame.codedWidth.toInt() ||
            height != frame.codedHeight.toInt()) release()
        if (codec == null && frame.key) {
            width = frame.codedWidth.toInt()
            height = frame.codedHeight.toInt()
            val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height)
            format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, 256 * 1024)
            codec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
            codec!!.configure(format, target, null, 0)
            codec!!.start()
            codec!!.setVideoScalingMode(MediaCodec.VIDEO_SCALING_MODE_SCALE_TO_FIT_WITH_CROPPING)
        }
        val decoder = codec ?: return
        val index = decoder.dequeueInputBuffer(10_000)
        if (index < 0) return release()
        checkNotNull(decoder.getInputBuffer(index)).put(frame.data)
        decoder.queueInputBuffer(index, 0, frame.data.size, frame.timestampUs.toLong(), 0)
        next = frame.unit + 1u
    }

    fun display() {
        val decoder = codec ?: return
        while (true) {
            val output = decoder.dequeueOutputBuffer(info, 0)
            // Surface 使用有效画面的宽高比。输出格式变化后恢复居中裁切，避免黑边挤压画面。
            if (output == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                decoder.setVideoScalingMode(MediaCodec.VIDEO_SCALING_MODE_SCALE_TO_FIT_WITH_CROPPING)
                continue
            }
            if (output < 0) return
            decoder.releaseOutputBuffer(output, true)
        }
    }
}
