package moe.iii.bork

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.PredictiveBackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.clearAndSetSemantics
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.collect

class MainActivity : ComponentActivity() {
    private val app get() = application as BorkApplication
    internal val requestAudio = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        if (app.ready) app.audio.result(it)
    }
    internal val pickFile = registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) {
        if (app.ready) app.documents.send(it)
    }
    internal val chooseOutput = registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) {
        if (app.ready) app.documents.receive(it)
    }
    internal val createReport = registerForActivityResult(ActivityResultContracts.CreateDocument("text/plain")) {
        if (app.ready) app.documents.writeDiagnostics(it)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (!app.ready) {
            setContentView(android.widget.TextView(this).apply {
                gravity = android.view.Gravity.CENTER
                text = if (resources.configuration.locales[0].language == "zh")
                    "无法打开 Bork 本地配置" else "Could not open Bork configuration"
            })
            return
        }
        app.activity = this
        setContent {
            val dark = app.model.darkMode()
            LaunchedEffect(dark) {
                val bars = SystemBarStyle.auto(0, 0) { dark }
                enableEdgeToEdge(bars, bars)
            }
            Navigation(app)
        }
    }

    override fun onStart() {
        super.onStart()
        if (!app.ready) return
        app.model.systemLanguage(resources.configuration.locales[0].toLanguageTag())
        app.model.updater?.resume()
        app.audio.resume()
    }

    override fun onStop() {
        if (app.ready && !isChangingConfigurations) app.audio.pause()
        super.onStop()
    }

    override fun onDestroy() {
        if (app.activity === this) app.activity = null
        super.onDestroy()
    }
}

@Composable
private fun Navigation(app: BorkApplication) {
    var progress by remember { mutableFloatStateOf(0f) }
    BackHandler(app.model.form != null) { app.model.form = null }
    PredictiveBackHandler(app.page != Page.Home) { events ->
        try {
            events.collect { progress = it.progress }
            app.back()
        } catch (_: CancellationException) {
            // 用户取消手势时保留原页及其输入。
        } finally {
            progress = 0f
        }
    }
    Box {
        val home = app.page == Page.Home && app.video == null
        Box(if (home) Modifier else Modifier.clearAndSetSemantics {}) {
            BorkPage(app.model, Page.Home, front = home)
        }
        if (app.page != Page.Home) {
            Box(Modifier.graphicsLayer { translationX = progress * size.width }) {
                BorkPage(app.model, app.page)
            }
        }
        app.video?.let { peer ->
            BackHandler { app.video = null }
            ScreenPlayer(app, peer)
        }
    }
}
