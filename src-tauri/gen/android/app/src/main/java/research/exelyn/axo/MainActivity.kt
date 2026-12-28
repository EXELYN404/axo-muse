package research.exelyn.axo

import android.content.ContentValues
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.MediaStore
import android.util.Log
import android.webkit.CookieManager
import android.webkit.URLUtil
import android.webkit.WebView
import android.widget.Toast
import androidx.core.view.WindowCompat
import co.exelyn.axo.overlay.AxoOverlayService
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLDecoder
import java.util.concurrent.Executors

class MainActivity : TauriActivity() {
  private val downloads = Executors.newSingleThreadExecutor()

  override fun onCreate(savedInstanceState: Bundle?) {
    // The web UI reserves room with env(safe-area-inset-*), which Android WebView
    // reports as 0, so the window keeps the system bars instead of drawing the
    // header under the status bar and the tabs under the gesture bar.
    WindowCompat.setDecorFitsSystemWindows(window, true)
    AxoOverlayService.deliverAction(intent?.getStringExtra("axo_open_action"))
    super.onCreate(savedInstanceState)
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    setIntent(intent)
    // The overlay menu is still open while the app comes to the front.
    AxoOverlayService.deliverAction(intent.getStringExtra("axo_open_action"))
  }

  // Tauri's Android WebView has no download listener, so anchors that point at
  // the engine's download/export endpoints would do nothing. Fetch the file in
  // the app and put it in the public Downloads folder (or the app's Downloads
  // folder on Android 8/9, where public Downloads needs a storage permission).
  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    webView.setDownloadListener { url, userAgent, contentDisposition, mimetype, _ ->
      val fileName = downloadFileName(url, contentDisposition)
      Toast.makeText(this, "Downloading $fileName…", Toast.LENGTH_SHORT).show()
      downloads.execute {
        try {
          val saved = saveDownload(url, userAgent, fileName, mimetype)
          Log.i("AxoDownload", "saved $url to $saved")
          runOnUiThread {
            Toast.makeText(this, "Saved to $saved", Toast.LENGTH_LONG).show()
          }
        } catch (error: Exception) {
          Log.e("AxoDownload", "download failed for $url", error)
          runOnUiThread {
            Toast.makeText(
              this,
              "Download failed: ${error.message ?: "unknown error"}",
              Toast.LENGTH_LONG,
            ).show()
          }
        }
      }
    }
  }

  private fun downloadFileName(url: String, contentDisposition: String?): String {
    val header = contentDisposition ?: ""
    val encoded = Regex("filename\\*\\s*=\\s*(?:UTF-8|utf-8)''([^;]+)")
      .find(header)?.groupValues?.get(1)
    val plain = Regex("filename\\s*=\\s*\"?([^\";]+)\"?")
      .find(header)?.groupValues?.get(1)
    val raw = encoded?.let { runCatching { URLDecoder.decode(it, "UTF-8") }.getOrNull() }
      ?: plain
      ?: URLUtil.guessFileName(url, header, null)
    return raw
      .substringAfterLast('/')
      .substringAfterLast('\\')
      .replace(Regex("[\\u0000-\\u001f]"), "")
      .trim()
      .ifEmpty { "download" }
  }

  private fun saveDownload(
    url: String,
    userAgent: String?,
    fileName: String,
    mimetype: String?,
  ): String {
    val connection = URL(url).openConnection() as HttpURLConnection
    connection.connectTimeout = 15_000
    connection.readTimeout = 30_000
    connection.instanceFollowRedirects = true
    if (!userAgent.isNullOrBlank()) {
      connection.setRequestProperty("User-Agent", userAgent)
    }
    CookieManager.getInstance().getCookie(url)?.let { cookie ->
      connection.setRequestProperty("Cookie", cookie)
    }
    connection.connect()
    try {
      val code = connection.responseCode
      if (code !in 200..299) {
        throw IOException("server answered HTTP $code")
      }
      val bytes = connection.inputStream.use { it.readBytes() }
      val mime = mimetype?.takeIf { it.isNotBlank() } ?: "application/octet-stream"
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        val values = ContentValues().apply {
          put(MediaStore.Downloads.DISPLAY_NAME, fileName)
          put(MediaStore.Downloads.MIME_TYPE, mime)
          put(MediaStore.Downloads.IS_PENDING, 1)
        }
        val collection = MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
        val item = contentResolver.insert(collection, values)
          ?: throw IOException("cannot create a Downloads entry")
        try {
          contentResolver.openOutputStream(item)?.use { it.write(bytes) }
            ?: throw IOException("cannot open the Downloads stream")
          val done = ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }
          contentResolver.update(item, done, null, null)
        } catch (error: Exception) {
          contentResolver.delete(item, null, null)
          throw error
        }
        return "Downloads/$fileName"
      }
      val dir = getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: filesDir
      dir.mkdirs()
      val file = File(dir, fileName)
      file.writeBytes(bytes)
      return file.absolutePath
    } finally {
      connection.disconnect()
    }
  }
}
