package research.exelyn.axo

import android.content.ContentValues
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.MediaStore
import android.speech.tts.TextToSpeech
import android.util.Log
import android.webkit.CookieManager
import android.webkit.JavascriptInterface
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
import java.util.Locale
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

class MainActivity : TauriActivity() {
  private val downloads = Executors.newSingleThreadExecutor()
  private var webView: WebView? = null
  private var tts: TextToSpeech? = null
  private val ttsReady = AtomicBoolean(false)
  private val pendingSpeak = ConcurrentLinkedQueue<String>()

  override fun onCreate(savedInstanceState: Bundle?) {
    WindowCompat.setDecorFitsSystemWindows(window, true)
    AxoOverlayService.deliverAction(intent?.getStringExtra("axo_open_action"))
    super.onCreate(savedInstanceState)

    try {
      tts = TextToSpeech(this) { status ->
        if (status == TextToSpeech.SUCCESS) {
          val engine = tts
          val locale = Locale.forLanguageTag("id-ID")
          val result = engine?.setLanguage(locale)
          if (result == TextToSpeech.LANG_MISSING_DATA || result == TextToSpeech.LANG_NOT_SUPPORTED) {
            engine?.setLanguage(Locale.getDefault())
          }
          ttsReady.set(true)
          Log.i("AxoTts", "native TTS ready")
          while (true) {
            val next = pendingSpeak.poll() ?: break
            speakNative(next)
          }
        } else {
          Log.e("AxoTts", "native TTS init failed: $status")
        }
      }
    } catch (error: Exception) {
      Log.e("AxoTts", "native TTS init threw", error)
    }
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    setIntent(intent)
    AxoOverlayService.deliverAction(intent.getStringExtra("axo_open_action"))
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    this.webView = webView
    // The voice call plays neural MP3 audio from the engine without a tap on
    // the audio element itself, so the WebView must not wait for a gesture.
    webView.settings.mediaPlaybackRequiresUserGesture = false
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
    webView.addJavascriptInterface(AxoTtsBridge(), "AxoTts")
  }

  private fun speakNative(text: String) {
    val engine = tts ?: return
    val params = android.os.Bundle().apply {
      putString(TextToSpeech.Engine.KEY_PARAM_UTTERANCE_ID, "axo-utterance")
    }
    engine.setOnUtteranceProgressListener(object : android.speech.tts.UtteranceProgressListener() {
      override fun onStart(utteranceId: String?) {
        runOnUiThread {
          webView?.evaluateJavascript(
            "window.dispatchEvent(new CustomEvent('axo-tts-start'));",
            null,
          )
        }
      }
      override fun onDone(utteranceId: String?) {
        runOnUiThread {
          webView?.evaluateJavascript(
            "window.dispatchEvent(new CustomEvent('axo-tts-end'));",
            null,
          )
        }
      }
      @Suppress("OVERRIDE_DEPRECATION")
      override fun onError(utteranceId: String?) {
        runOnUiThread {
          webView?.evaluateJavascript(
            "window.dispatchEvent(new CustomEvent('axo-tts-end'));",
            null,
          )
        }
      }
    })
    engine.speak(text, TextToSpeech.QUEUE_FLUSH, params, "axo-utterance")
  }

  inner class AxoTtsBridge {
    @JavascriptInterface
    fun speak(text: String) {
      val line = text.trim()
      if (line.isEmpty()) return
      if (!ttsReady.get()) {
        pendingSpeak.offer(line)
        return
      }
      runOnUiThread { speakNative(line) }
    }

    @JavascriptInterface
    fun cancel() {
      runOnUiThread { tts?.stop() }
    }

    @JavascriptInterface
    fun isReady(): Boolean = ttsReady.get()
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

  override fun onDestroy() {
    tts?.stop()
    tts?.shutdown()
    tts = null
    super.onDestroy()
  }
}
