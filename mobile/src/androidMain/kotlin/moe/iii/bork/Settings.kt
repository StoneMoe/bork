package moe.iii.bork

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt
import moe.iii.bork.bindings.publicRouteUsesTunnel

@Composable
internal fun Settings(model: Model) = with(model.state) {
    var tab by remember { mutableIntStateOf(0) }
    val titles = listOf(t("语音", "Voice"), t("偏好", "Preferences"), t("诊断", "Diagnostics"))
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        @OptIn(ExperimentalMaterial3Api::class)
        PrimaryScrollableTabRow(tab, edgePadding = 0.dp, minTabWidth = maxWidth / titles.size,
            containerColor = androidx.compose.ui.graphics.Color.Transparent) {
            titles.forEachIndexed { index, title ->
                Tab(tab == index, { tab = index }, text = { Text(title, maxLines = 1, softWrap = false) })
            }
        }
    }
    key(tab) {
        Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            when (tab) {
                0 -> Voice(model)
                1 -> Preferences(model)
                else -> Diagnostics(model)
            }
        }
    }
}

@Composable
private fun Voice(model: Model) = with(model.state) {
    Panel {
        Gain(t("扬声器", "Speaker"), audio.outputGain) { model.gain("outputGain", it) }
        Gain(t("麦克风", "Microphone"), audio.inputGain) { model.gain("inputGain", it) }
        if (audio.capture) {
            LinearProgressIndicator(progress = { audio.level / 100f },
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp).padding(bottom = 14.dp),
                color = if (audio.clipped) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.tertiary)
        }
        if (model.denied) {
            TextButton(model.host::permissions, Modifier.fillMaxWidth()) {
                Text(t("在系统设置中允许录音", "Allow recording in system settings"))
            }
        }
    }
    if (model.inRoom) {
        Panel {
            Setting(t("本次通话在后台继续", "Keep this call in the background"),
                t("切到游戏后保持当前麦克风状态。离房后自动关闭。",
                    "Keep the current microphone state when switching apps. Resets when you leave."),
                model.keepCall, model.host::backgroundCall)
        }
    }
    Panel {
        Setting(t("回声消除", "Echo cancellation"),
            t("减少扬声器声音被麦克风再次收录的可能性", "Reduce speaker audio picked up by the microphone"),
            audio.echo) { model.set("echo", it) }
        Setting(t("智能降噪", "Noise suppression"),
            t("抑制键盘、风扇等常见背景噪声", "Suppress keyboard, fan and other background noise"),
            audio.noise) { model.set("noise", it) }
        Setting(t("响度平衡", "Volume normalization"),
            t("自动平衡不同成员的音量大小", "Balance the volume of different members"),
            audio.normalize) { model.set("normalize", it) }
    }
}

@Composable
private fun Setting(title: String, hint: String, enabled: Boolean, toggle: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().toggleable(enabled, role = Role.Switch, onValueChange = toggle)
        .padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.titleMedium)
            Text(hint, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Spacer(Modifier.width(12.dp))
        Switch(enabled, null)
    }
}

@Composable
private fun Gain(label: String, gain: Int, commit: (Int) -> Unit) {
    var value by remember(gain) { mutableFloatStateOf(gain.toFloat()) }
    Column(Modifier.padding(horizontal = 16.dp).padding(top = 14.dp)) {
        Row {
            Text(label, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
            Text("${value.roundToInt()}%", color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Slider(value, { value = it }, Modifier.semantics { contentDescription = label },
            valueRange = 0f..200f, onValueChangeFinished = { commit(value.roundToInt()) })
    }
}

@Composable
private fun Preferences(model: Model) = with(model.state) {
    var name by remember(nickname) { mutableStateOf(nickname) }
    val focus = LocalFocusManager.current
    val save = { model.send("nickname", name); focus.clearFocus() }
    OutlinedTextField(name, { name = it }, Modifier.fillMaxWidth(), singleLine = true,
        label = { Text(t("昵称", "Nickname")) },
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions(onDone = { save() }),
        trailingIcon = {
            if (nickname != name) TextButton(save) { Text(t("保存", "Save")) }
        })
    Column {
        Label(t("主题", "Theme"))
        val system = t("跟随系统", "System")
        Options(theme, listOf("system" to system, "light" to t("浅色", "Light"), "dark" to t("深色", "Dark"))) {
            model.send("theme", it)
        }
        Label(t("语言", "Language"))
        Options(language, listOf("auto" to system, "zh-CN" to "简体中文", "en" to "English")) {
            model.send("language", it)
        }
    }
    SoftwarePanel(model)
}

@Composable
private fun Options(value: String, choices: List<Pair<String, String>>, choose: (String) -> Unit) {
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        SingleChoiceSegmentedButtonRow(
            Modifier.horizontalScroll(rememberScrollState()).widthIn(min = maxWidth)
        ) {
            choices.forEachIndexed { i, (key, label) ->
                SegmentedButton(value == key, { choose(key) },
                    SegmentedButtonDefaults.itemShape(i, choices.size)) {
                    Text(label, Modifier.width(IntrinsicSize.Max), maxLines = 1, softWrap = false)
                }
            }
        }
    }
}

@Composable
private fun Diagnostics(model: Model) = with(model.state) {
    val viaTunnel = remember { publicRouteUsesTunnel() }
    Panel {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(t("房间连接", "Room connections"), style = MaterialTheme.typography.titleMedium)
            val peers = room?.members.orEmpty()
            val direct = peers.count { it.direct }
            val relayed = peers.size - direct
            Text(if (room == null) t("未加入房间", "Outside a room")
                else t("直连 $direct · 转发 $relayed", "$direct direct · $relayed via peers"))
            Text(t("公网出口", "Internet route"), style = MaterialTheme.typography.titleMedium)
            Text(when (viaTunnel) {
                true -> t("检测到隧道", "Tunnel detected")
                false -> t("未检测到隧道", "No tunnel detected")
                null -> t("无法判断", "Unknown")
            })
            Text(t("音频设备", "Audio devices"), style = MaterialTheme.typography.titleMedium)
            Text(when {
                audio.capture && audio.playback -> t("已启动采集和播放", "Capture and playback active")
                audio.capture -> t("仅采集", "Capture only")
                audio.playback -> t("仅播放", "Playback only")
                else -> t("未启动", "Inactive")
            })
            issue?.let { Text(message(it), color = MaterialTheme.colorScheme.error) }
        }
    }
    Panel {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(t("诊断报告", "Diagnostic report"), style = MaterialTheme.typography.titleMedium)
            Text(t("报告包含近期日志、本机和其他成员的 IP 地址。请仅与可信的人分享。",
                "The report includes recent logs and IP addresses for you and other members. Share it only with people you trust."),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            OutlinedButton(model.host::saveDiagnostics, Modifier.fillMaxWidth()) {
                Text(t("另存为…", "Save as…"))
            }
        }
    }
}
