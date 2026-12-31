package moe.iii.bork

import android.content.ContentResolver
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Paint
import android.media.ExifInterface
import android.media.ExifInterface.*
import android.net.Uri
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import moe.iii.bork.bindings.Client
import java.io.ByteArrayOutputStream
import java.io.InputStream
import kotlin.math.roundToInt

private const val MAX_BYTES = 512 * 1024
private const val MAX_EDGE = 1600
private val photoWork = Dispatchers.IO.limitedParallelism(2)

internal class ChatPhoto(val bytes: ByteArray, val width: Int, val height: Int, val preview: ImageBitmap)

internal suspend fun ChatPhoto.openPreview(): ImageBitmap =
    withContext(photoWork) { decodePhoto(bytes, width, height, MAX_EDGE) }

// 从系统选择器读取，先查尺寸再采样。即使是很大的相机原片，也不分配整张图片的像素。
internal suspend fun ContentResolver.prepareChatPhoto(uri: Uri): ChatPhoto? = withContext(photoWork) {
    runCatching {
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        input(uri) { BitmapFactory.decodeStream(it, null, options) }
        require(options.outWidth.toLong() * options.outHeight <= 80_000_000)
        require(options.outWidth in 1..32768 && options.outHeight in 1..32768)
        val orientation = input(uri) { ExifInterface(it).getAttributeInt(TAG_ORIENTATION, ORIENTATION_NORMAL) }
        options.sample(2304)
        val bitmap = input(uri) { checkNotNull(BitmapFactory.decodeStream(it, null, options)) }
        try {
            bitmap.encodePhoto(orientation)
        } finally {
            bitmap.recycle()
        }
    }.getOrNull()
}

private fun <T> ContentResolver.input(uri: Uri, read: (InputStream) -> T): T =
    checkNotNull(openAssetFileDescriptor(uri, "r")).use { file ->
        require(file.length <= 32L * 1024 * 1024)
        file.createInputStream().use(read)
    }

private fun BitmapFactory.Options.sample(edge: Int) {
    inJustDecodeBounds = false
    inSampleSize = 1
    while (maxOf(outWidth, outHeight) / inSampleSize > edge) inSampleSize *= 2
}

private fun Bitmap.encodePhoto(orientation: Int): ChatPhoto? {
    val encoded = ByteArrayOutputStream()
    for (edge in intArrayOf(MAX_EDGE, 1200, 900, 675)) {
        val image = upright(orientation, edge)
        try {
            encoded.reset()
            check(image.compress(Bitmap.CompressFormat.JPEG, 84, encoded))
            if (encoded.size() > MAX_BYTES) continue
            val data = encoded.toByteArray()
            val preview = decodePhoto(data, image.width, image.height, 240)
            return ChatPhoto(data, image.width, image.height, preview)
        } finally {
            image.recycle()
        }
    }
    return null
}

// 把 EXIF 的翻转和旋转直接画进新位图。重新编码只保留像素，不转发原片的定位和设备信息。
private fun Bitmap.upright(orientation: Int, edge: Int): Bitmap {
    val degrees = when (orientation) {
        ORIENTATION_ROTATE_90, ORIENTATION_TRANSVERSE -> 90
        ORIENTATION_ROTATE_180, ORIENTATION_FLIP_VERTICAL -> 180
        ORIENTATION_ROTATE_270, ORIENTATION_TRANSPOSE -> 270
        else -> 0
    }
    val flip = orientation in intArrayOf(ORIENTATION_FLIP_HORIZONTAL, ORIENTATION_FLIP_VERTICAL,
        ORIENTATION_TRANSPOSE, ORIENTATION_TRANSVERSE)
    val scale = minOf(1f, edge.toFloat() / maxOf(width, height))
    val w = (width * scale).roundToInt().coerceAtLeast(1)
    val h = (height * scale).roundToInt().coerceAtLeast(1)
    val sideways = degrees % 180 != 0
    val result = Bitmap.createBitmap(if (sideways) h else w, if (sideways) w else h, Bitmap.Config.ARGB_8888)
    val canvas = Canvas(result)
    canvas.drawColor(android.graphics.Color.WHITE)
    canvas.translate(result.width / 2f, result.height / 2f)
    canvas.rotate(degrees.toFloat())
    canvas.scale(if (flip) -scale else scale, scale)
    canvas.drawBitmap(this, -width / 2f, -height / 2f, Paint(Paint.FILTER_BITMAP_FLAG))
    return result
}

internal suspend fun Client.loadChatPhoto(message: ChatMessage, full: Boolean): ImageBitmap? =
    withContext(photoWork) {
        runCatching {
            val data = checkNotNull(chatImage(message.id))
            decodePhoto(data, message.width, message.height, if (full) MAX_EDGE else 640)
        }.getOrNull()
    }

private fun decodePhoto(data: ByteArray, width: Int, height: Int, edge: Int): ImageBitmap {
    require(data.size in 1..MAX_BYTES && width in 1..MAX_EDGE && height in 1..MAX_EDGE)
    val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(data, 0, data.size, options)
    require(options.outMimeType == "image/jpeg" && options.outWidth == width && options.outHeight == height)
    options.sample(edge)
    return checkNotNull(BitmapFactory.decodeByteArray(data, 0, data.size, options)).asImageBitmap()
}
