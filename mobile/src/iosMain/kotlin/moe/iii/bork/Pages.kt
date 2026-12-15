package moe.iii.bork

import androidx.compose.ui.window.ComposeUIViewController

fun makePage(model: Model, page: Page) = ComposeUIViewController { BorkPage(model, page) }
