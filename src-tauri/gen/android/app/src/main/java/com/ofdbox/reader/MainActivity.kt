package com.ofdbox.reader

import android.content.Intent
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
}
