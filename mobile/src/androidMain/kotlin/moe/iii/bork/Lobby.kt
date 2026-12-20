package moe.iii.bork

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp

@Composable
internal fun Lobby(app: BorkApplication) {
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())
        .padding(horizontal = 8.dp, vertical = 24.dp),
        verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
        val form = app.model.form
        if (form == null) Choices(app.model) else Entry(app, form)
        Spacer(Modifier.height(48.dp))
    }
}

@Composable
private fun Choices(model: Model) = with(model.state) {
    val colors = MaterialTheme.colorScheme
    val shape = RoundedCornerShape(14.dp)
    Button({ model.form = Form.Create }, Modifier.fillMaxWidth().heightIn(min = 58.dp),
        shape = shape, colors = ButtonDefaults.buttonColors(
            containerColor = colors.onBackground, contentColor = colors.background)) {
        Symbol(Glyph.Add)
        Spacer(Modifier.width(10.dp))
        Text(t("创建房间", "Create room"), style = MaterialTheme.typography.titleMedium)
    }
    Spacer(Modifier.height(12.dp))
    OutlinedButton({ model.form = Form.Join }, Modifier.fillMaxWidth().heightIn(min = 58.dp),
        shape = shape, border = BorderStroke(1.dp, colors.outlineVariant),
        colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.onSurface)) {
        Symbol(Glyph.Join)
        Spacer(Modifier.width(10.dp))
        Text(t("加入房间", "Join room"), style = MaterialTheme.typography.titleMedium)
    }
    if (recent.isEmpty()) return@with
    Spacer(Modifier.height(26.dp))
    Label(t("最近房间", "Recent rooms"))
    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        recent.forEach { item ->
            Surface(shape = CircleShape, border = BorderStroke(1.dp, colors.outlineVariant)) {
                Row(Modifier.widthIn(max = 220.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(item.name, Modifier.weight(1f, fill = false).clickable { model.send("rejoin", item.id) }
                        .padding(start = 18.dp, top = 14.dp, bottom = 14.dp),
                        style = MaterialTheme.typography.bodyMedium, maxLines = 1,
                        overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
                    Action(Glyph.Close, t("移除", "Remove") + " " + item.name) { model.send("forget", item.id) }
                }
            }
        }
    }
}

@Composable
private fun Entry(app: BorkApplication, form: Form) = with(app.model.state) {
    val model = app.model
    val create = form == Form.Create
    val title = if (create) t("创建房间", "Create room") else t("加入房间", "Join room")
    val focus = remember { FocusRequester() }
    var value by remember(form) { mutableStateOf("") }
    val submit = { model.send(if (create) "create" else "join", value) }
    Text(title, style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.SemiBold)
    Spacer(Modifier.height(18.dp))
    if (!create) {
        ScanButton(app)
        Spacer(Modifier.height(14.dp))
    }
    OutlinedTextField(value, { value = it }, Modifier.fillMaxWidth().focusRequester(focus),
        label = { Text(if (create) t("房间名称", "Room name") else t("粘贴邀请链接或邀请码", "Paste an invite link or code")) },
        placeholder = { if (!create) Text("bork://join/…") },
        singleLine = create, minLines = if (create) 1 else 3, maxLines = if (create) 1 else 5,
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done, autoCorrectEnabled = false),
        keyboardActions = KeyboardActions(onDone = { if (value.isNotBlank()) submit() }))
    Spacer(Modifier.height(18.dp))
    Button(submit, Modifier.fillMaxWidth().heightIn(min = 50.dp), enabled = value.isNotBlank(),
        shape = RoundedCornerShape(12.dp)) { Text(title) }
    TextButton({ model.form = null }) { Text(t("返回", "Back")) }
    if (create) LaunchedEffect(Unit) { focus.requestFocus() }
}
