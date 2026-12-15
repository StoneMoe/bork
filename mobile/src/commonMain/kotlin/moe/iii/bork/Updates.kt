package moe.iii.bork

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.serialization.Serializable

@Serializable
internal enum class UpdatePhase {
    Checking, Current, Available, Downloading, Ready, CheckFailed, DownloadFailed,
}

@Serializable
internal data class UpdateInfo(
    val phase: UpdatePhase,
    val version: String,
    val received: Long,
    val size: Long,
) {
    val visible get() = when (phase) {
        UpdatePhase.Checking, UpdatePhase.Current, UpdatePhase.CheckFailed -> false
        else -> true
    }
    val progress get() = received / size.coerceAtLeast(1).toFloat()
}

internal interface AppUpdater {
    val info: UpdateInfo
    val canInstall: Boolean
    val installing: Boolean
    val installFailed: Boolean
    fun resume()
    fun check()
    fun download()
    fun install()
}

@Composable
internal fun UpdateIndicator(model: Model) {
    val info = model.updater?.info ?: return
    if (!info.visible) return
    val ready = info.phase == UpdatePhase.Ready
    val tint = if (ready) MaterialTheme.colorScheme.tertiary else MaterialTheme.colorScheme.primary
    Box(contentAlignment = Alignment.Center) {
        if (info.phase == UpdatePhase.Downloading) {
            CircularProgressIndicator(progress = { info.progress }, modifier = Modifier.size(34.dp),
                strokeWidth = 2.dp, trackColor = MaterialTheme.colorScheme.outlineVariant)
        }
        Action(if (ready) Glyph.Verified else Glyph.Download,
            model.state.t("查看更新 ${info.version}", "View update ${info.version}"), tint) {
            model.showingUpdate = true
        }
    }
}

@Composable
internal fun SoftwarePanel(model: Model) = with(model.state) {
    val updater = model.updater
    val info = updater?.info
    val description = when {
        info == null -> t("通过安装渠道获取更新", "Updates come from your app provider")
        info.phase == UpdatePhase.Checking -> t("正在检查更新…", "Checking for updates…")
        info.phase == UpdatePhase.Current -> t("已是最新版本", "Up to date")
        info.phase == UpdatePhase.CheckFailed -> t("暂时无法检查更新", "Couldn’t check for updates")
        else -> t("新版本 ${info.version}", "Update ${info.version}")
    }
    Panel {
        Row(Modifier.padding(16.dp).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Column(Modifier.weight(1f)) {
                Text("Bork ${model.version}", style = MaterialTheme.typography.titleMedium)
                Text(description, style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            if (updater != null && info != null) {
                when {
                    info.visible -> TextButton({ model.showingUpdate = true }) { Text(t("查看", "View")) }
                    info.phase == UpdatePhase.Checking -> CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
                    else -> TextButton(updater::check) { Text(t("检查更新", "Check now")) }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun UpdateSheet(model: Model) = with(model.state) {
    val updater = model.updater ?: return@with
    val info = updater.info
    val ready = info.phase == UpdatePhase.Ready
    val colors = MaterialTheme.colorScheme
    val tint = if (ready) colors.tertiary else colors.primary
    val close = { model.showingUpdate = false }
    ModalBottomSheet(onDismissRequest = close, containerColor = colors.surface,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())
            .padding(horizontal = 24.dp).padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(18.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                Surface(Modifier.size(48.dp), shape = CircleShape, color = tint.copy(alpha = 0.12f)) {
                    Box(contentAlignment = Alignment.Center) {
                        Symbol(if (ready) Glyph.Verified else Glyph.Download, tint)
                    }
                }
                Column(Modifier.weight(1f)) {
                    Text("Bork ${info.version}", style = MaterialTheme.typography.titleLarge,
                        fontWeight = FontWeight.SemiBold)
                    Text(t("当前版本 ${model.version}", "Installed ${model.version}") + "  ·  " + fileSize(info.size),
                        style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
                }
                Action(Glyph.Close, t("关闭", "Close"), onClick = close)
            }
            when (info.phase) {
                UpdatePhase.Downloading -> {
                    LinearProgressIndicator(progress = { info.progress }, modifier = Modifier.fillMaxWidth())
                    Text(t("已下载 ${fileSize(info.received)}", "Downloaded ${fileSize(info.received)}"),
                        style = MaterialTheme.typography.bodyMedium, color = colors.onSurfaceVariant)
                }
                UpdatePhase.Ready -> InstallActions(model, updater)
                else -> {
                    val failed = info.phase == UpdatePhase.DownloadFailed
                    Text(if (failed) t("下载或验证失败。请重新下载。", "Download or verification failed. Try again.")
                        else t("下载后自动校验，安装前需确认。",
                            "Bork verifies the download and asks before installing."),
                        style = MaterialTheme.typography.bodyMedium,
                        color = if (failed) colors.error else colors.onSurfaceVariant)
                    Button(updater::download, Modifier.fillMaxWidth().heightIn(min = 50.dp)) {
                        Text(if (failed) t("重试", "Try again") else t("下载更新", "Download update"))
                    }
                }
            }
        }
    }
}

@Composable
private fun InstallActions(model: Model, updater: AppUpdater) = with(model.state) {
    val hint = when {
        room != null -> t("更新包已验证。离开房间后即可安装。", "Update verified. Leave the room before installing.")
        updater.installing -> t("正在交给系统安装…", "Opening the installer…")
        !updater.canInstall -> t("更新包已验证。请在系统设置中允许 Bork 安装应用，然后返回此处。",
            "Update verified. Allow installs from Bork in system settings, then come back here.")
        updater.installFailed -> t("安装未完成，当前版本仍可使用。", "Couldn’t install. You can keep using this version.")
        else -> t("验证通过。安装时会关闭 Bork。", "Update verified. Bork will close during installation.")
    }
    Text(hint, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    if (room == null) {
        Button(updater::install, Modifier.fillMaxWidth().heightIn(min = 50.dp), enabled = !updater.installing) {
            when {
                updater.installing -> CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
                updater.canInstall -> Text(t("安装更新", "Install update"))
                else -> Text(t("打开系统设置", "Open settings"))
            }
        }
    }
}
