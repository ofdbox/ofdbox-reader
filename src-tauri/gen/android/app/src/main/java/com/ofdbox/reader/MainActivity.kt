package com.ofdbox.reader

import android.content.Intent
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import android.os.Bundle

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    // Kept non edge-to-edge: Android WebView does not expose the inset values that
    // `env(safe-area-inset-*)` needs, so drawing under the status bar would hide the reader's
    // top bar. Revisit together with a native inset bridge if immersive reading is wanted.
    super.onCreate(savedInstanceState)
    // Launched by "Open with": keep the document for the shell to pick up.
    ExternalOpen.capture(this, intent)
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    ExternalOpen.capture(this, intent)
  }
  private var webView: WebView? = null

  /**
   * Tauri disables its own back handling, so the reader screen would exit the app instead of
   * going home. Ask the page first: it answers `true` when it consumed the gesture.
   */
  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    this.webView = webView
    onBackPressedDispatcher.addCallback(
      this,
      object : OnBackPressedCallback(true) {
        override fun handleOnBackPressed() {
          val view = webView
          if (view == null) {
            finish()
            return
          }
          view.evaluateJavascript("window.__ofdboxBack ? window.__ofdboxBack() : false") { result ->
            if (result != "true") finish()
          }
        }
      }
    )
  }
}