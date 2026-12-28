package research.exelyn.axo

import android.os.Bundle
import androidx.core.view.WindowCompat

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    // The web UI reserves room with env(safe-area-inset-*), which Android WebView
    // reports as 0, so the window keeps the system bars instead of drawing the
    // header under the status bar and the tabs under the gesture bar.
    WindowCompat.setDecorFitsSystemWindows(window, true)
    super.onCreate(savedInstanceState)
  }
}
