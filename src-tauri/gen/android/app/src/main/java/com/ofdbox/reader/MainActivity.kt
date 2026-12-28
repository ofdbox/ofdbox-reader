package com.ofdbox.reader

import android.content.Intent
import android.os.Bundle
import android.view.WindowManager
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat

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
  private var presenting = false

  /**
   * Presentation mode owns the system bars and the screen-on flag on Android. The reader UI
   * calls this through the JS bridge so the desktop and mobile browsers keep their own handlers.
   */
  private inner class PresentationBridge {
    @JavascriptInterface
    fun setPresentationActive(active: Boolean) {
      applyPresentationMode(active)
    }
  }

  private fun applyPresentationMode(active: Boolean) {
    runOnUiThread {
      presenting = active
      val window = window
      val controller = WindowCompat.getInsetsController(window, window.decorView)
      if (active) {
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        controller.systemBarsBehavior =
          WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        controller.hide(WindowInsetsCompat.Type.systemBars())
      } else {
        window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        controller.show(WindowInsetsCompat.Type.systemBars())
        WindowCompat.setDecorFitsSystemWindows(window, true)
      }
    }
  }

  override fun onWindowFocusChanged(hasFocus: Boolean) {
    super.onWindowFocusChanged(hasFocus)
    if (hasFocus && presenting) applyPresentationMode(true)
  }

  override fun onResume() {
    super.onResume()
    if (presenting) applyPresentationMode(true)
  }

  /**
   * Tauri disables its own back handling, so the reader screen would exit the app instead of
   * going home. Ask the page first: it answers `true` when it consumed the gesture.
   */
  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    this.webView = webView
    webView.addJavascriptInterface(PresentationBridge(), "OfdboxPresentation")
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