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
import android.util.Base64
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.WindowManager
import android.webkit.JavascriptInterface
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.core.app.NotificationCompat
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import kotlin.math.hypot

// A foreground service that keeps the Axo companion floating above other apps
// (SYSTEM_ALERT_WINDOW). It renders a self-contained page in a transparent
// WebView: the tauri:// asset protocol belongs to the app's own WebView, so a
// remote URL here only ever shows the browser error page.
class AxoOverlayService : Service() {
    companion object {
        private const val CHANNEL = "axo-overlay"
        private const val NOTIFICATION = 7
        private const val PREFS = "axo_overlay"
        private const val BUBBLE_DP = 64

        private var instance: AxoOverlayService? = null
        private var state = "idle"
        private var label = ""
        private var mode = "chat"
        private var attention = false
        private var enabled = true
        private var theme = "light"
        private var pendingAction: String? = null

        /** MainActivity hands the intent's overlay action to the running web app. */
        @Synchronized
        fun deliverAction(action: String?) {
            if (!action.isNullOrEmpty()) pendingAction = action
        }

        /** The web app drains the queued action once it is in the foreground. */
        @Synchronized
        fun takeAction(): String {
            val action = pendingAction ?: ""
            pendingAction = null
            return action
        }

        // The plush body (src/assets/companion/plush.png) with the CSS face on top,
        // drawn at bubble size so it stays crisp on every density.
        private val PAGE = """
            <!doctype html><html><head><meta charset="utf-8">
            <meta name="viewport" content="width=device-width,initial-scale=1">
            <style>
            *{box-sizing:border-box;-webkit-tap-highlight-color:transparent;-webkit-user-select:none;user-select:none}
            html,body{margin:0;padding:0;background:transparent;overflow:hidden;
              font:500 13px/1.15 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif;color:#f4f4f6}
            #pill{display:inline-flex;align-items:center;gap:9px;padding:4px;border-radius:999px;
              background:transparent;border:1px solid transparent;
              transition:background .25s ease,padding .25s ease,border-color .25s ease,box-shadow .25s ease}
            #pill[data-state="idle"] .label{display:none}
            #pill:not([data-state="idle"]){padding:5px 14px 5px 5px;background:rgba(20,20,24,.86);
              border-color:rgba(255,255,255,.12);box-shadow:0 10px 26px rgba(0,0,0,.38);
              backdrop-filter:blur(16px);-webkit-backdrop-filter:blur(16px)}
            #pill[data-attention="true"]{box-shadow:0 0 0 2px rgba(56,189,248,.55),0 10px 26px rgba(0,0,0,.38)}
            #wrap{display:inline-flex;flex-direction:column;align-items:flex-start;gap:6px;width:max-content}
            #menu{display:none;flex-direction:column;width:184px;padding:4px;border-radius:18px;
              background:rgba(20,20,24,.92);border:1px solid rgba(255,255,255,.12);
              box-shadow:0 12px 30px rgba(0,0,0,.42);backdrop-filter:blur(16px);-webkit-backdrop-filter:blur(16px)}
            #wrap[data-open="true"] #menu{display:flex}
            #menu button{display:flex;align-items:center;gap:8px;width:100%;height:42px;padding:0 12px;
              border:0;border-radius:14px;background:transparent;color:#f4f4f6;font:500 13px/1 system-ui,sans-serif;text-align:left}
            #menu button:active{background:rgba(255,255,255,.1)}
            #menu b{display:grid;place-items:center;width:24px;height:24px;border-radius:50%;
              background:rgba(56,189,248,.18);color:#7dd3fc;font-size:12px}
            .disc{position:relative;flex:none;width:46px;height:46px;border-radius:50%;overflow:hidden;
              background:radial-gradient(circle at 50% 35%,#fff,#ececee);box-shadow:0 6px 16px rgba(0,0,0,.35);
              transform-origin:50% 88%;animation:breathe 5.2s ease-in-out infinite}
            .body{position:absolute;inset:0;background:__PLUSH__ center/100% 100% no-repeat;
              filter:hue-rotate(-38deg) saturate(1.7);transform:rotate(-3deg)}
            .face{position:absolute;left:26.5%;top:20.5%;width:48.5%;height:41%;border-radius:44% 48% 45% 46%;
              background:radial-gradient(ellipse at 35% 28%,#fff6ea,#ecd0b4);
              box-shadow:inset 0 1px 2px rgba(179,150,122,.35),inset 0 -2px 3px #d8b395}
            .face i{position:absolute;top:37%;left:16%;width:12%;height:14%;border-radius:50%;
              background:radial-gradient(circle at 34% 30%,rgba(255,255,255,.6) 0 18%,#1a130e 26%);
              animation:blink 6.4s infinite}
            .face i+i{left:auto;right:16%}
            .face b{position:absolute;left:37%;top:52%;width:26%;height:10%;
              border-bottom:1px solid #3b2a22;border-radius:0 0 50% 50%/0 0 100% 100%}
            .label{max-width:172px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis;letter-spacing:.1px}
            #pill[data-state="working"] .disc,#pill[data-state="thinking"] .disc,
            #pill[data-state="running"] .disc{animation:bob 1.9s ease-in-out infinite}
            @keyframes breathe{0%,100%{transform:translateY(0) scale(1)}50%{transform:translateY(-1.5px) scale(1.02)}}
            @keyframes bob{0%,100%{transform:translateY(0) rotate(-2deg)}50%{transform:translateY(-3px) rotate(2deg)}}
            @keyframes blink{0%,92%,100%{transform:scaleY(1)}95%{transform:scaleY(.12)}}
            @keyframes soft{0%,100%{opacity:1}50%{opacity:.82}}
            @media (prefers-reduced-motion: reduce){
              .disc{animation:soft 6s ease-in-out infinite}
              .face i{animation:none}
            }
            </style></head><body>
            <div id="wrap" data-open="false">
            <div id="pill" data-state="idle"><div class="disc"><div class="body"></div>
            <div class="face"><i></i><i></i><b></b></div></div><div class="label" id="label"></div></div>
            <div id="menu" role="menu">
              <button type="button" data-action="chat"><b>C</b>Buka Chat</button>
              <button type="button" data-action="call"><b>T</b>Telepon Axo</button>
              <button type="button" data-action="goals"><b>G</b>Tugas &amp; Goals</button>
              <button type="button" data-action="clipboard"><b>Q</b>Clipboard</button>
            </div>
            </div>
            <script>
            (function(){
              var wrap=document.getElementById('wrap'),pill=document.getElementById('pill'),label=document.getElementById('label');
              function measure(){
                var r=wrap.getBoundingClientRect();
                try{AxoOverlay.resize(Math.ceil(r.width),Math.ceil(r.height));}catch(e){}
              }
              function closeMenu(){
                if(wrap.dataset.open!=='true')return;
                wrap.dataset.open='false';
                requestAnimationFrame(measure);
              }
              window.__axoOverlayUpdate=function(s){
                if(!s)return;
                pill.dataset.state=s.state||'idle';
                pill.dataset.attention=s.attention?'true':'false';
                label.textContent=s.label||'';
                document.documentElement.dataset.theme=s.theme||'dark';
                requestAnimationFrame(measure);
              };
              // A tap without a drag: the first opens the 4-row action list,
              // the next picks a row or closes it. Kotlin passes local CSS px.
              window.__axoOverlayTap=function(x,y){
                if(wrap.dataset.open!=='true'){
                  wrap.dataset.open='true';
                  requestAnimationFrame(measure);
                  return;
                }
                var hit=document.elementFromPoint(x,y);
                var row=hit&&hit.closest?hit.closest('[data-action]'):null;
                if(row){
                  var action=row.getAttribute('data-action');
                  try{AxoOverlay.action(action);}catch(e){}
                }
                closeMenu();
              };
              try{window.__axoOverlayUpdate(JSON.parse(AxoOverlay.getPresence()));}catch(_){}
              measure();setTimeout(measure,60);
            })();
            </script></body></html>
        """.trimIndent()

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
    private var appInForeground = false

    private var touchDownX = 0f
    private var touchDownY = 0f
    private var touchStartX = 0
    private var touchStartY = 0
    private var touchMoved = false
    private var layoutPending = false

    private val lifecycleObserver = object : DefaultLifecycleObserver {
        override fun onStart(owner: LifecycleOwner) {
            appInForeground = true
            applyVisibility()
        }

        override fun onStop(owner: LifecycleOwner) {
            appInForeground = false
            applyVisibility()
        }
    }

    private fun applyVisibility() {
        val view = webView ?: return
        onUiThread { view.visibility = if (appInForeground) View.GONE else View.VISIBLE }
    }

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
            .setSmallIcon(R.drawable.axo_mark)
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
            ProcessLifecycleOwner.get().lifecycle.addObserver(lifecycleObserver)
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
        view.isVerticalScrollBarEnabled = false
        view.overScrollMode = View.OVER_SCROLL_NEVER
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
        val bubble = (BUBBLE_DP * density).toInt()
        val params = WindowManager.LayoutParams(
            bubble,
            bubble,
            type,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE,
            PixelFormat.TRANSLUCENT,
        )
        params.gravity = Gravity.TOP or Gravity.START
        val prefs = getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        params.x = prefs.getInt("x", (16 * density).toInt())
        params.y = prefs.getInt("y", (180 * density).toInt())
        windowManager.addView(view, params)
        webView = view
        layoutParams = params
        appInForeground =
            ProcessLifecycleOwner.get().lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)
        view.visibility = if (appInForeground) View.GONE else View.VISIBLE
        attachTouch(view)
        view.loadDataWithBaseURL(null, page(), "text/html", "utf-8", null)
    }

    /**
     * Dragging happens here rather than in the page: `MotionEvent.rawX/rawY` are
     * screen coordinates, so moving the window cannot shift the pointer under the
     * finger the way `clientX/clientY` inside the window do. Layout updates are
     * coalesced to one per frame, which keeps the bubble glued to the finger.
     */
    private fun attachTouch(view: WebView) {
        val slop = ViewConfiguration.get(this).scaledTouchSlop
        view.setOnTouchListener { _, event ->
            val params = layoutParams ?: return@setOnTouchListener false
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    touchDownX = event.rawX
                    touchDownY = event.rawY
                    touchStartX = params.x
                    touchStartY = params.y
                    touchMoved = false
                    true
                }

                MotionEvent.ACTION_MOVE -> {
                    val dx = event.rawX - touchDownX
                    val dy = event.rawY - touchDownY
                    if (!touchMoved && hypot(dx, dy) > slop) touchMoved = true
                    if (touchMoved) {
                        moveOverlay(params, (touchStartX + dx).toInt(), (touchStartY + dy).toInt())
                    }
                    true
                }

                MotionEvent.ACTION_UP -> {
                    if (touchMoved) savePosition(params) else tapOverlay(event, params)
                    touchMoved = false
                    true
                }

                MotionEvent.ACTION_CANCEL -> {
                    if (touchMoved) savePosition(params)
                    touchMoved = false
                    true
                }

                else -> true
            }
        }
    }

    /** Tap toggles the bubble menu; taps on a row are resolved inside the page. */
    private fun tapOverlay(event: MotionEvent, params: WindowManager.LayoutParams) {
        val view = webView ?: return
        val density = resources.displayMetrics.density
        val x = (event.rawX - params.x) / density
        val y = (event.rawY - params.y) / density
        onUiThread {
            view.evaluateJavascript("window.__axoOverlayTap && window.__axoOverlayTap($x,$y)", null)
        }
    }

    private fun moveOverlay(params: WindowManager.LayoutParams, x: Int, y: Int) {
        params.x = x
        params.y = y
        keepOnScreen(params)
        // Keep the grab point under the finger when the clamp pulls the window
        // back at an edge, so the bubble does not lag behind the next move.
        if (params.x != x) touchStartX += params.x - x
        if (params.y != y) touchStartY += params.y - y
        if (layoutPending) return
        layoutPending = true
        webView?.postOnAnimation {
            layoutPending = false
            val view = webView ?: return@postOnAnimation
            try {
                getSystemService(WindowManager::class.java).updateViewLayout(view, params)
            } catch (_: Exception) {
                // The window can disappear between frames.
            }
        }
    }

    private fun page(): String {
        val plush = try {
            assets.open("axo/plush.png").use { Base64.encodeToString(it.readBytes(), Base64.NO_WRAP) }
        } catch (_: Exception) {
            ""
        }
        val image = if (plush.isEmpty()) "none" else "url(data:image/png;base64,$plush)"
        return PAGE.replace("__PLUSH__", image)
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

    private fun keepOnScreen(params: WindowManager.LayoutParams) {
        val metrics = resources.displayMetrics
        params.x = params.x.coerceIn(0, (metrics.widthPixels - params.width).coerceAtLeast(0))
        params.y = params.y.coerceIn(0, (metrics.heightPixels - params.height).coerceAtLeast(0))
    }

    private inner class Bridge {
        @JavascriptInterface
        fun resize(width: Int, height: Int) {
            val view = webView ?: return
            val params = layoutParams ?: return
            val density = resources.displayMetrics.density
            val floor = (BUBBLE_DP * density).toInt()
            val nextWidth = (width * density).toInt().coerceAtLeast(floor)
            val nextHeight = (height * density).toInt().coerceAtLeast(floor)
            onUiThread {
                if (params.width == nextWidth && params.height == nextHeight) return@onUiThread
                params.width = nextWidth
                params.height = nextHeight
                keepOnScreen(params)
                getSystemService(WindowManager::class.java).updateViewLayout(view, params)
            }
        }

        @JavascriptInterface
        fun action(name: String) {
            onUiThread { openChat(name) }
        }

        @JavascriptInterface
        fun getPresence(): String = current()
    }

    private fun savePosition(params: WindowManager.LayoutParams) {
        getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .edit()
            .putInt("x", params.x)
            .putInt("y", params.y)
            .apply()
    }

    private fun openChat(action: String = "chat") {
        val intent = packageManager.getLaunchIntentForPackage(packageName)?.apply {
            addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK or
                    Intent.FLAG_ACTIVITY_SINGLE_TOP or
                    Intent.FLAG_ACTIVITY_REORDER_TO_FRONT,
            )
            putExtra("axo_open_chat", true)
            putExtra("axo_open_action", action)
        } ?: return
        startActivity(intent)
    }

    override fun onDestroy() {
        try {
            ProcessLifecycleOwner.get().lifecycle.removeObserver(lifecycleObserver)
        } catch (_: Exception) {
            // The process may be tearing down.
        }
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
