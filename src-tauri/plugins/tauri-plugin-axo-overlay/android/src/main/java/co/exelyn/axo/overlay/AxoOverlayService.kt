package co.exelyn.axo.overlay

import android.annotation.SuppressLint
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.PixelFormat
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.provider.Settings
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.webkit.JavascriptInterface
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.core.app.NotificationCompat

// A foreground service that keeps the Axo companion floating above other
// apps (SYSTEM_ALERT_WINDOW). It renders the shared overlay page in a
// transparent WebView, so the mascot animation and the live progress capsule
// stay in sync with the web bridge.
class AxoOverlayService : Service() {
    companion object {
        private const val CHANNEL = "axo-overlay"
        private const val NOTIFICATION = 7
        private const val PREFS = "axo_overlay"

        private var instance: AxoOverlayService? = null
        private var state = "idle"
        private var label = ""
        private var mode = "chat"
        private var attention = false
        private var enabled = true
        private var theme = "light"

        @Synchronized
        fun update(
            context: Context,
            nextState: String,
            nextLabel: String,
            nextMode: String,
            nextAttention: Boolean,
            nextEnabled: Boolean,
            nextTheme: String,
        ) {
            state = nextState
            label = nextLabel
            mode = nextMode
            attention = nextAttention
            enabled = nextEnabled
            theme = nextTheme
            val service = instance
            if (!enabled) {
                context.stopService(Intent(context, AxoOverlayService::class.java))
                return
            }
            if (!Settings.canDrawOverlays(context)) return
            if (service != null) {
                service.push(current())
            } else {
                val intent = Intent(context, AxoOverlayService::class.java)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    context.startForegroundService(intent)
                } else {
                    context.startService(intent)
                }
            }
        }

        @Synchronized
        fun setLabel(nextLabel: String) {
            label = nextLabel
            instance?.push(current())
        }

        @Synchronized
        fun setState(nextState: String) {
            state = nextState
            if (state == "idle") label = ""
            instance?.push(current())
        }

        private fun escape(value: String): String = value
            .replace("\\", "\\\\")
            .replace("\"", "\\\"")
            .replace("\n", " ")
            .replace("\r", " ")

        private fun current(): String =
            "{\"state\":\"${escape(state)}\",\"label\":\"${escape(label)}\"," +
                "\"mode\":\"${escape(mode)}\",\"attention\":$attention," +
                "\"enabled\":$enabled,\"theme\":\"${escape(theme)}\"}"
    }

    private var webView: WebView? = null
    private var layoutParams: WindowManager.LayoutParams? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val manager = getSystemService(NotificationManager::class.java)
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL, "Axo floating companion", NotificationManager.IMPORTANCE_MIN),
            )
        }
        val launch = packageManager.getLaunchIntentForPackage(packageName)
        val pendingIntent = if (launch != null) {
            PendingIntent.getActivity(
                this,
                0,
                launch,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
        } else {
            null
        }
        val builder = NotificationCompat.Builder(this, CHANNEL)
            .setSmallIcon(applicationInfo.icon)
            .setContentTitle("Axo is at hand")
            .setContentText("Tap to open Axo")
            .setSilent(true)
            .setOngoing(true)
        if (pendingIntent != null) builder.setContentIntent(pendingIntent)
        val notification = builder.build()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(
                NOTIFICATION,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE,
            )
        } else {
            startForeground(NOTIFICATION, notification)
        }
        if (instance == null) {
            instance = this
            try {
                showOverlay()
            } catch (_: Exception) {
                stopSelf()
            }
        }
        push(current())
        return START_STICKY
    }

    @SuppressLint("SetJavaScriptEnabled", "AddJavascriptInterface")
    private fun showOverlay() {
        val windowManager = getSystemService(WindowManager::class.java)
        val density = resources.displayMetrics.density
        val view = WebView(this)
        view.setBackgroundColor(0)
        view.setLayerType(View.LAYER_TYPE_SOFTWARE, null)
        view.settings.javaScriptEnabled = true
        view.settings.domStorageEnabled = true
        view.webViewClient = WebViewClient()
        view.addJavascriptInterface(Bridge(), "AxoOverlay")
        @Suppress("DEPRECATION")
        val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY
        } else {
            WindowManager.LayoutParams.TYPE_PHONE
        }
        val prefs = getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val params = WindowManager.LayoutParams(
            (300 * density).toInt(),
            (132 * density).toInt(),
            type,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
            PixelFormat.TRANSLUCENT,
        )
        params.gravity = Gravity.TOP or Gravity.START
        params.x = prefs.getInt("x", (16 * density).toInt())
        params.y = prefs.getInt("y", (160 * density).toInt())
        windowManager.addView(view, params)
        webView = view
        layoutParams = params
        view.loadUrl("https://tauri.localhost/overlay.html?native=android")
    }

    private val mainHandler by lazy { Handler(Looper.getMainLooper()) }

    private fun onUiThread(block: () -> Unit) {
        if (Looper.myLooper() == Looper.getMainLooper()) block() else mainHandler.post(block)
    }

    private fun push(json: String) {
        val view = webView ?: return
        val script = "window.__axoOverlayUpdate && window.__axoOverlayUpdate($json)"
        onUiThread { view.evaluateJavascript(script, null) }
    }

    private inner class Bridge {
        @JavascriptInterface
        fun dragBy(dx: Float, dy: Float) {
            val view = webView ?: return
            val params = layoutParams ?: return
            val density = resources.displayMetrics.density
            onUiThread {
                params.x = (params.x + (dx * density).toInt()).coerceAtLeast(0)
                params.y = (params.y + (dy * density).toInt()).coerceAtLeast(0)
                getSystemService(WindowManager::class.java).updateViewLayout(view, params)
            }
        }

        @JavascriptInterface
        fun savePosition() {
            val params = layoutParams ?: return
            getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .edit()
                .putInt("x", params.x)
                .putInt("y", params.y)
                .apply()
        }

        @JavascriptInterface
        fun getPresence(): String = current()

        @JavascriptInterface
        fun openChat() {
            val intent = packageManager.getLaunchIntentForPackage(packageName)?.apply {
                addFlags(
                    Intent.FLAG_ACTIVITY_NEW_TASK or
                        Intent.FLAG_ACTIVITY_SINGLE_TOP or
                        Intent.FLAG_ACTIVITY_REORDER_TO_FRONT,
                )
                putExtra("axo_open_chat", true)
            } ?: return
            onUiThread { startActivity(intent) }
        }
    }

    override fun onDestroy() {
        webView?.let { view ->
            try {
                getSystemService(WindowManager::class.java).removeView(view)
            } catch (_: Exception) {
                // The window may already be gone.
            }
            view.destroy()
        }
        webView = null
        layoutParams = null
        if (instance === this) instance = null
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null
}
