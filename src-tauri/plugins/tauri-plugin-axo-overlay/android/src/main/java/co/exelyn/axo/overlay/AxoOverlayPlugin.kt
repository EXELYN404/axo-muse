package co.exelyn.axo.overlay

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

// The bridge between the Axo web app and the Android floating overlay.
// axoPresence, axoProgress and axoState mirror the web bridge names.
@TauriPlugin
class AxoOverlayPlugin(private val activity: Activity) : Plugin(activity) {
    // Presence updates arrive with every stream step, so the permission screen is
    // opened at most once per enable cycle instead of on each update.
    private var askedForOverlay = false

    @Command
    fun axoPresence(invoke: Invoke) {
        val args = invoke.parseArgs(PresenceArgs::class.java)
        if (!args.enabled) askedForOverlay = false
        if (args.enabled && !Settings.canDrawOverlays(activity) && !askedForOverlay) {
            askedForOverlay = true
            val intent = Intent(
                Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                Uri.parse("package:${activity.packageName}"),
            )
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            activity.startActivity(intent)
        }
        AxoOverlayService.update(
            activity,
            args.state,
            args.label,
            args.mode,
            args.attention,
            args.enabled,
            args.theme,
        )
        invoke.resolve()
    }

    @Command
    fun axoProgress(invoke: Invoke) {
        val args = invoke.parseArgs(ProgressArgs::class.java)
        AxoOverlayService.setLabel(args.label)
        invoke.resolve()
    }

    @Command
    fun axoTakeAction(invoke: Invoke) {
        val result = JSObject()
        result.put("action", AxoOverlayService.takeAction())
        invoke.resolve(result)
    }

    @Command
    fun axoState(invoke: Invoke) {
        val args = invoke.parseArgs(StateArgs::class.java)
        AxoOverlayService.setState(args.state)
        invoke.resolve()
    }
}

@InvokeArg
class PresenceArgs {
    var state: String = "idle"
    var label: String = ""
    var mode: String = "chat"
    var attention: Boolean = false
    var enabled: Boolean = true
    var theme: String = "light"
}

@InvokeArg
class ProgressArgs {
    var label: String = ""
}

@InvokeArg
class StateArgs {
    var state: String = "idle"
}
