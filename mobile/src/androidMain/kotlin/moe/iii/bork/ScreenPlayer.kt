package moe.iii.bork

import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.media.MediaFormat
import android.os.Build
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
import moe.iii.bork.bindings.DecoderEvent
import moe.iii.bork.bindings.Frame
import moe.iii.bork.bindings.VideoCodec
import moe.iii.bork.bindings.VideoStream
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer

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
                    val decoder = Player(target, video)
                    try {
                        while (isActive && target.isValid) {
                            val frame = video.nextFrame(30u)
                            if (frame != null) {
                                ratio = frame.width.toFloat() / frame.height.toFloat()
                            }
                            decoder.process(frame)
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

private fun MediaCodecInfo.backend(): DecoderEvent {
    // Android 10 以前没有可靠的硬件标识，保留系统排序。
    if (Build.VERSION.SDK_INT < 29) return DecoderEvent.SYSTEM
    return when {
        isHardwareAccelerated -> DecoderEvent.HARDWARE
        isSoftwareOnly -> DecoderEvent.SOFTWARE
        else -> DecoderEvent.SYSTEM
    }
}

private val VideoCodec.mime: String get() = when (this) {
    VideoCodec.H264 -> MediaFormat.MIMETYPE_VIDEO_AVC
    VideoCodec.HEVC -> MediaFormat.MIMETYPE_VIDEO_HEVC
    VideoCodec.AV1 -> MediaFormat.MIMETYPE_VIDEO_AV1
}

// 旧系统无法区分软硬件时继续走 H.264。即使厂商枚举出了新格式，也要检查实际尺寸和帧率。
private fun MediaCodecInfo.supports(type: VideoCodec, width: Int, height: Int): Boolean {
    if (type.mime !in supportedTypes) return false
    if (type == VideoCodec.H264) return true
    if (Build.VERSION.SDK_INT < 29 || !isHardwareAccelerated) return false
    return try {
        val caps = getCapabilitiesForType(type.mime)
        val profile = if (type == VideoCodec.HEVC) {
            MediaCodecInfo.CodecProfileLevel.HEVCProfileMain
        } else {
            MediaCodecInfo.CodecProfileLevel.AV1ProfileMain8
        }
        caps.profileLevels.any { it.profile == profile } &&
            caps.videoCapabilities?.areSizeAndRateSupported(width, height, 30.0) == true
    } catch (_: RuntimeException) {
        false
    }
}

// MediaCodec 启动时单独接收参数集。HEVC 合并 VPS、SPS、PPS，AVC 分开提交 SPS 和 PPS。
private fun Frame.codecData(): List<ByteBuffer> {
    if (codec == VideoCodec.AV1) return emptyList()
    val hevc = codec == VideoCodec.HEVC
    val buffers = List(if (hevc) 1 else 2) { ByteArrayOutputStream() }
    var start = -1
    fun parameter(end: Int) {
        if (start !in 0 until end) return
        val header = data[start].toInt()
        val type = if (hevc) (header ushr 1) and 63 else header and 31
        if (hevc && type !in 32..34) return
        val buffer = buffers.getOrNull(if (hevc) 0 else type - 7) ?: return
        buffer.write(byteArrayOf(0, 0, 0, 1))
        buffer.write(data, start, end - start)
    }
    var zeros = 0
    for (i in data.indices) {
        if (data[i].toInt() == 1 && zeros >= 2) {
            parameter(i - zeros)
            start = i + 1
        }
        zeros = if (data[i].toInt() == 0) zeros + 1 else 0
    }
    parameter(data.size - zeros)
    if (buffers.any { it.size() == 0 }) return emptyList()
    return buffers.map { ByteBuffer.wrap(it.toByteArray()) }
}

private class Player(private val target: Surface, private val video: VideoStream) {
    private val decoders = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos
        .filterNot { it.isEncoder }
        .filterNot { Build.VERSION.SDK_INT >= 29 && it.isAlias }
        .sortedByDescending { it.backend() == DecoderEvent.HARDWARE }
    private var candidates = emptyList<MediaCodecInfo>()
    private var generation = 0u
    private var type = VideoCodec.H264
    private var selected = 0
    private val info = MediaCodec.BufferInfo()
    private var codec: MediaCodec? = null
    private var next: UInt? = null
    private var width = 0
    private var height = 0
    private var pending = 0

    init {
        // 首帧前先按共享的最低档位通告，收到新的编码尺寸后再筛选一次。
        video.setCodecs(
            decoders.any { it.supports(VideoCodec.HEVC, 640, 360) },
            decoders.any { it.supports(VideoCodec.AV1, 640, 360) },
        )
    }

    fun release() {
        codec?.release()
        codec = null
        pending = 0
    }

    fun process(frame: Frame?) {
        if (frame != null) prepare(frame)
        do {
            try {
                if (frame != null) push(frame)
                display()
                return
            } catch (error: Exception) {
                release()
                if (!target.isValid) throw error
                selected++
                if (selected >= candidates.size) {
                    video.decoderEvent(DecoderEvent.FAILED, generation)
                    if (type == VideoCodec.H264) throw error
                    return // 保留观看请求，等待分享者换流。
                }
                video.decoderEvent(DecoderEvent.RETRY, generation)
            }
            // 关键帧带解码配置，可以立即换解码器重试。预测帧必须等下一张关键帧。
        } while (frame?.key == true)
    }

    private fun prepare(frame: Frame) {
        if (generation != frame.generation) {
            generation = frame.generation
            type = frame.codec
            width = frame.codedWidth.toInt()
            height = frame.codedHeight.toInt()
            candidates = decoders.filter { it.supports(type, width, height) }
            selected = 0
            next = null
        }
        if (frame.unit != next) release()
    }

    private fun open(key: Frame): MediaCodec {
        val candidate = candidates.getOrNull(selected) ?: error("没有可用的视频解码器")
        val format = MediaFormat.createVideoFormat(type.mime, width, height)
        key.codecData().forEachIndexed { index, bytes -> format.setByteBuffer("csd-$index", bytes) }
        format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, 256 * 1024)
        val decoder = MediaCodec.createByCodecName(candidate.name)
        codec = decoder
        decoder.configure(format, target, null, 0)
        decoder.start()
        decoder.setVideoScalingMode(MediaCodec.VIDEO_SCALING_MODE_SCALE_TO_FIT_WITH_CROPPING)
        video.decoderEvent(candidate.backend(), generation)
        return decoder
    }

    private fun push(frame: Frame) {
        val decoder = codec ?: if (frame.key) open(frame) else return
        if (pending > 0) display()
        val index = decoder.dequeueInputBuffer(30_000)
        if (index < 0) {
            if (type != VideoCodec.H264) error("视频解码器未释放输入缓冲区")
            return release()
        }
        checkNotNull(decoder.getInputBuffer(index)).put(frame.data)
        decoder.queueInputBuffer(index, 0, frame.data.size, frame.timestampUs.toLong(), 0)
        pending++
        next = frame.unit + 1u
    }

    private fun display() {
        val decoder = codec ?: return
        while (true) {
            val output = decoder.dequeueOutputBuffer(info, 0)
            // Surface 使用有效画面的宽高比。输出格式变化后恢复居中裁切，避免黑边挤压画面。
            if (output == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                decoder.setVideoScalingMode(MediaCodec.VIDEO_SCALING_MODE_SCALE_TO_FIT_WITH_CROPPING)
                continue
            }
            if (output < 0) {
                // 部分驱动接受输入后一直无输出。只统计连续送入的帧，网络停顿不算解码失败。
                check(pending < 16)
                return
            }
            decoder.releaseOutputBuffer(output, true)
            pending = 0
        }
    }
}
