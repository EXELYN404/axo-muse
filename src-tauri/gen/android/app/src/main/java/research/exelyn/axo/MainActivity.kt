package research.exelyn.axo

import android.content.Intent
import android.os.Bundle
import androidx.core.view.WindowCompat
import co.exelyn.axo.overlay.AxoOverlayService

class MainActivity : TauriActivity() {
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
}
