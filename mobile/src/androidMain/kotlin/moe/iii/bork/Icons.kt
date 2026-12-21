package moe.iii.bork

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

internal enum class Glyph(val path: String) {
    Add("M12 5 V19 M5 12 H19"),
    Join("M3 12 H15 M10 7 L15 12 L10 17 M14 3 H19 Q21 3 21 5 V19 Q21 21 19 21 H14"),
    Back("M20 12 H4 M11 5 L4 12 L11 19"),
    Close("M6 6 L18 18 M6 18 L18 6"),
    Warning("M12 3 L22 21 H2 Z M12 9 V14 M12 17 V17.2"),
    Download("M12 3 V15 M7 10 L12 15 L17 10 M4 15 V18 Q4 21 7 21 H17 Q20 21 20 18 V15"),
    Verified("M12 3 L20 6 V11 Q20 17 12 21 Q4 17 4 11 V6 Z M8.5 11.5 L11 14 L15.5 9.5"),
    Settings("M4 7 H9 M15 7 H20 M4 17 H11 M17 17 H20 M15 7 A3 3 0 1 1 9 7 A3 3 0 1 1 15 7 M17 17 A3 3 0 1 1 11 17 A3 3 0 1 1 17 17"),
    Mic("M9 5 A3 3 0 0 1 15 5 V11 A3 3 0 0 1 9 11 Z M5 10 V11 A7 7 0 0 0 19 11 V10 M12 18 V22"),
    MicOff("M9 5 Q9 2 12 2 Q15 2 15 5 V11 M9 9 V11 Q9 14 12 14 M5 10 V11 Q5 18 12 18 Q15 18 17 16 M19 13 V10 M12 18 V22 M3 3 L21 21"),
    Speaker("M3 9 H7 L12 5 V19 L7 15 H3 Z M16 9 Q19 12 16 15 M19 6 Q25 12 19 18"),
    Silent("M3 9 H7 L12 5 V19 L7 15 H3 Z M16 10 L21 15 M16 15 L21 10"),
    Share("M12 15 V3 M7 8 L12 3 L17 8 M5 12 V19 Q5 21 7 21 H17 Q19 21 19 19 V12"),
    Copy("M9 9 H20 V21 H9 Z M15 5 V3 H4 V15 H5"),
    Check("M4 12 L9 17 L20 6"),
    Scan("M3 8 V5 Q3 3 5 3 H8 M16 3 H19 Q21 3 21 5 V8 M21 16 V19 Q21 21 19 21 H16 M8 21 H5 Q3 21 3 19 V16 M5 12 H19"),
    Files("M3 7 Q3 5 5 5 H10 L12 8 H19 Q21 8 21 10 V17 Q21 19 19 19 H5 Q3 19 3 17 Z M3 11 H21"),
    Attach("M9 13 L15 7 Q19 5 18 9 L10 17 Q6 20 4 16 Q3 13 6 10 L13 3 Q19 -1 22 6 Q23 9 20 12 L12 20 Q6 25 2 19"),
    Screen("M3 4 H21 V17 H3 Z M8 21 H16 M12 17 V21"),
    Leave("M3 16 Q-1 12 6 9 Q12 7 18 9 Q25 12 21 16 L17 15 Q16 15 16 12 Q12 11 8 12 Q8 15 7 15 Z"),
}

@Composable
internal fun Symbol(glyph: Glyph, tint: Color = LocalContentColor.current) {
    val path = remember(glyph) { PathParser().parsePathString(glyph.path).toPath() }
    Canvas(Modifier.size(22.dp)) {
        scale(size.width / 24f, pivot = androidx.compose.ui.geometry.Offset.Zero) {
            drawPath(path, tint, style = Stroke(1.8f, cap = StrokeCap.Round, join = StrokeJoin.Round))
        }
    }
}

@Composable
internal fun Action(
    glyph: Glyph,
    name: String,
    color: Color = MaterialTheme.colorScheme.onSurfaceVariant,
    onClick: () -> Unit,
) {
    IconButton(onClick, Modifier.semantics { contentDescription = name }) { Symbol(glyph, color) }
}
