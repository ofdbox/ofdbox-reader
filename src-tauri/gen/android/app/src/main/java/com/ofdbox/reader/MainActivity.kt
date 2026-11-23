package com.ofdbox.reader

import android.os.Bundle

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    // Kept non edge-to-edge: Android WebView does not expose the inset values that
    // `env(safe-area-inset-*)` needs, so drawing under the status bar would hide the reader's
    // top bar. Revisit together with a native inset bridge if immersive reading is wanted.
    super.onCreate(savedInstanceState)
  }
}
