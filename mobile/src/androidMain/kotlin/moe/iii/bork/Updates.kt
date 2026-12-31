package moe.iii.bork

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp

internal interface UpdateInstaller {
    val canInstall: Boolean
    val installing: Boolean
    val installFailed: Boolean
    fun download()
    fun install()
}

private val UpdateInfo.icon get() = if (hasUpdate) Glyph.Download else Glyph.Update

@Composable
internal fun UpdateIndicator(model: Model) {
    val info = model.updateInfo ?: return WebsiteMenu(model)
    val action = model.updateAction ?: return
    val ready = info.phase == UpdatePhase.Ready
    val tint = if (ready) MaterialTheme.colorScheme.tertiary else MaterialTheme.colorScheme.primary
    Box(contentAlignment = Alignment.Center) {
        if (info.phase == UpdatePhase.Downloading) {
            CircularProgressIndicator(progress = { info.progress }, modifier = Modifier.size(34.dp),
                strokeWidth = 2.dp, trackColor = MaterialTheme.colorScheme.outlineVariant)
        }
        Action(info.icon, action, tint) {
            model.checkUpdate()
            model.showingUpdate = true
        }
    }
}

@Composable
private fun WebsiteMenu(model: Model) {
    var open by remember { mutableStateOf(false) }
    val action = model.updateAction ?: if (open) model.websiteAction else return
    val visit = websiteClick(model)
    Box {
        Action(Glyph.Update, action, MaterialTheme.colorScheme.primary) { open = true }
        DropdownMenu(expanded = open, onDismissRequest = { open = false },
            shape = RoundedCornerShape(16.dp), containerColor = MaterialTheme.colorScheme.surface) {
            DropdownMenuItem(
                text = { Text(model.websiteAction, color = MaterialTheme.colorScheme.primary) },
                onClick = { open = false; visit() },
            )
        }
    }
}

@Composable
private fun websiteClick(model: Model): () -> Unit {
    val browser = LocalUriHandler.current
    return {
        try {
            browser.openUri(model.websiteUrl)
        } catch (_: IllegalArgumentException) {
            model.notifyUser("websiteFailed")
        }
    }
}

@Composable
internal fun SoftwarePanel(model: Model) = with(model.state) {
    val info = model.updateInfo
    val description = if (info?.phase == UpdatePhase.Current) t("已是最新版本", "Up to date")
        else info?.title(this)
    Panel {
        Row(Modifier.padding(16.dp).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Column(Modifier.weight(1f)) {
                Text("Bork ${model.version}", style = MaterialTheme.typography.titleMedium)
                if (description == null) {
                    TextButton(websiteClick(model), contentPadding = PaddingValues(0.dp)) { Text(model.websiteAction) }
                } else {
                    Text(description, style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            if (info != null) {
                when {
                    info.hasUpdate -> TextButton({ model.showingUpdate = true }) { Text(t("查看", "View")) }
                    info.phase == UpdatePhase.Checking -> CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
                    else -> TextButton(model::checkUpdate) { Text(t("检查更新", "Check now")) }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun UpdateSheet(model: Model) = with(model.state) {
    val updater = model.updater ?: return@with
    if (updater !is UpdateInstaller) return@with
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
                if (info.hasUpdate) {
                    Surface(Modifier.size(48.dp), shape = CircleShape, color = tint.copy(alpha = 0.12f)) {
                        Box(contentAlignment = Alignment.Center) { Symbol(info.icon, tint) }
                    }
                }
                Column(Modifier.weight(1f)) {
                    Text(info.title(model.state), style = MaterialTheme.typography.titleLarge,
                        fontWeight = FontWeight.SemiBold)
                    if (info.hasUpdate) Text("Bork ${info.version}  ·  ${fileSize(info.size)}",
                        style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
                }
                Action(Glyph.Close, t("关闭", "Close"), onClick = close)
            }
            when (info.phase) {
                UpdatePhase.Checking -> LinearProgressIndicator(Modifier.fillMaxWidth())
                UpdatePhase.Current -> Text(t("请稍后再检查。", "Please check again later."))
                UpdatePhase.CheckFailed -> Button(model::checkUpdate, Modifier.fillMaxWidth().heightIn(min = 50.dp)) {
                    Text(t("重试", "Try again"))
                }
                UpdatePhase.Downloading -> {
                    LinearProgressIndicator(progress = { info.progress }, modifier = Modifier.fillMaxWidth())
                    Text(t("已下载 ${fileSize(info.received)}", "Downloaded ${fileSize(info.received)}"),
                        style = MaterialTheme.typography.bodyMedium, color = colors.onSurfaceVariant)
                }
                UpdatePhase.Ready -> InstallActions(model, updater)
                UpdatePhase.Available, UpdatePhase.DownloadFailed -> {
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
private fun InstallActions(model: Model, updater: UpdateInstaller) = with(model.state) {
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
