package com.ofdbox.reader

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.util.Log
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
    Log.i("OFDBox", "capture: action=${intent?.action} data=${intent?.data}")
    trace(context, "capture: action=${intent?.action} data=${intent?.data}")
    if (intent == null || intent.action != Intent.ACTION_VIEW) return
    val uri: Uri = intent.data ?: return
    try {
      // The grant the intent carries only lasts for this activity, and reading the URI from
      // Rust goes through another layer, so the bytes are copied while the grant is valid.
      val directory = File(context.filesDir, "incoming").apply { mkdirs() }
      val name = queryDisplayName(context, uri)
      val target = File(directory, name)
      context.contentResolver.openInputStream(uri)?.use { input ->
        target.outputStream().use { output -> input.copyTo(output) }
      }
      File(context.filesDir, PENDING_FILE).writeText(target.absolutePath)
      trace(context, "capture: copied $uri to ${target.absolutePath}")
    } catch (error: Exception) {
      trace(context, "capture: cannot copy the document: $error")
      // Losing the hand-off only costs one manual open.
    }
  }
  /**
   * Appends to a file under the app's external files directory. logcat output from a release
   * build is not always visible, and this is the only way to see whether the hand-off ran.
   */
  /** Display name of the document, falling back to a neutral one. */
  private fun queryDisplayName(context: Context, uri: Uri): String {
    val projection = arrayOf(android.provider.OpenableColumns.DISPLAY_NAME)
    return try {
      context.contentResolver.query(uri, projection, null, null, null)?.use { cursor ->
        if (cursor.moveToFirst()) {
          val index = cursor.getColumnIndex(projection[0])
          if (index >= 0) cursor.getString(index)?.takeIf { it.isNotBlank() } ?: "document"
          else "document"
        } else "document"
      } ?: "document"
    } catch (error: Exception) {
      "document"
    }
  }

  @JvmStatic
  fun trace(context: Context, message: String) {
    try {
      val directory = context.getExternalFilesDir(null) ?: return
      val stamp = java.text.SimpleDateFormat("HH:mm:ss.SSS", java.util.Locale.US)
        .format(java.util.Date())
      File(directory, "diag.log").appendText("$stamp $message\n")
    } catch (error: Exception) {
      Log.e("OFDBox", "trace failed", error)
    }
  }
}