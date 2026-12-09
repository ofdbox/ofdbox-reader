package com.ofdbox.reader

import android.content.Context
import android.content.Intent
import android.net.Uri
import java.io.File

/**
 * Remembers a document the system asked the app to open ("Open with", share sheet).
 *
 * The URI is written to a file in the app's own storage instead of being pushed into Rust
 * over JNI: the shell polls [PENDING_FILE] when it starts or comes back to the foreground,
 * which keeps working when the WebView is recreated and needs no class loading tricks.
 */
object ExternalOpen {
  private const val PENDING_FILE = "pending-open.txt"

  /** Stores the URI of a VIEW intent, if there is one. */
  @JvmStatic
  fun capture(context: Context, intent: Intent?) {
    if (intent == null || intent.action != Intent.ACTION_VIEW) return
    val uri: Uri = intent.data ?: return
    try {
      // The picker of the calling app only grants access for this session unless the grant
      // is persisted here.
      context.contentResolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
    } catch (error: SecurityException) {
      // Not every provider supports it; the shell can still read the URI in this process.
    }
    try {
      File(context.filesDir, PENDING_FILE).writeText(uri.toString())
    } catch (error: Exception) {
      // Losing the hand-off only costs one manual open.
    }
  }
}
