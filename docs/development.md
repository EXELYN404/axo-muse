# Development

## Requirements

- Node.js 22.21 or newer
- Rust 1.77 or newer (stable) with `cargo`
- Obscura, the Browser tab's stealth engine: `./scripts/fetch-obscura.sh` drops it in
  `.build/obscura` (gitignored). A Chromium binary (`chromium`, `chromium-browser`, or
  `google-chrome` on `PATH`, or `AXO_CHROMIUM`) is the fallback when Obscura is absent
- Tauri prerequisites only when building the native shells

## Ports

| Port | Service | Purpose |
| ---- | ------- | ------- |
| 12000 | `axo-server` | Engine: `/health`, `/api/*`, `/v1/*` |
| 12001 | Vite | Web UI, proxying `/health`, `/api`, `/v1` to 12000 |

`vite.config.ts` reads `AXO_BACKEND` (default `http://127.0.0.1:12000`) and `AXO_WEB_PORT`
(default `12001`), and accepts `*.prod-runtime.all-hands.dev` hosts so a forwarded port works
without editing configuration.

## Run everything

```bash
npm ci
./dev-all.sh
```

`dev-all.sh` builds the engine if needed, starts `axo-server` on 12000, waits for `/health`,
then starts Vite on 12001. Logs go to `.data/logs/`. `Ctrl-C` stops both.

## Run the pieces

```bash
cargo run --release --manifest-path axo-rust/Cargo.toml -p axo-server
npm run dev
```

## Checks

```bash
npm run check   # tsc --noEmit + vitest run
npm run build   # type-check + production bundle
cargo test --manifest-path axo-rust/Cargo.toml
cargo build --release --manifest-path axo-rust/Cargo.toml -p axo-server
```

## Data the engine keeps

Everything lives under `.cache/` in the repository root unless `AXO_DATA` says otherwise:

- `.cache/axo.db` — providers, models, keys (encrypted), usage, approvals, settings
- `.cache/registry/registry.db` — the skill registry index
- `workspace/.browser-profile/` — the persistent browser profile
- `workspace/` — files Axo writes, grouped into projects

Delete the directory to reset the engine. Conversations and goals live in the browser's
IndexedDB, so clearing site data resets those.

## Native shells

`src-tauri/` configures the Tauri v2 bundle for the Windows EXE and the Android APK. Both
link the Rust engine: the app starts `axo-server` in-process on `127.0.0.1:12000` at launch, so
a packaged build needs no terminal and no sidecar process.

```bash
npx tauri dev            # window on the Vite dev server, engine from dev-all.sh or in-process
npx tauri build          # Windows NSIS installer, MSI package, and axo.exe
npx tauri android build --apk --target aarch64 armv7  # arm64-v8a + armeabi-v7a APK
```

Engine data lives in the platform app-data directory (`<app data>/engine`), with the workspace
in `<app data>/engine/workspace`.

On Windows the shell also tries to start `axo-voice-pipecat/server.py` on `127.0.0.1:12002`
when the script and a Python runtime (`AXO_PIPECAT_PYTHON`, a bundled `.venv`, or `python` on
`PATH`) are available. Set `AXO_PIPECAT=0` to disable it. When it is absent — always the case
on Android — `/api/voice/status` reports `mode: native` and the UI uses the Rust/WebAudio voice
path.

### Android

`src-tauri/gen/android` holds the generated Gradle project: `minSdk 26` (Android 8.0),
`targetSdk 34`, and the `arm64-v8a`/`armeabi-v7a` ABIs. `network_security_config.xml` allows
cleartext for loopback hosts only, which the WebView needs to reach the embedded engine.

Prerequisites: JDK 17, Android SDK with platform 36 and build-tools 36, NDK `26.3.11579264`,
and the `aarch64-linux-android` plus `armv7-linux-androideabi` Rust targets. Set `ANDROID_HOME`
and `NDK_HOME` before building.

```bash
npx tauri android init   # only when gen/android is missing
```

`.github/workflows/build-release.yml` builds both targets on every push to `master`: the APK is
uploaded as `Axo-Android-APK` and the installer plus `axo.exe` as `Axo-Windows-EXE`. Release
signing reads `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, and
`ANDROID_KEY_PASSWORD` from repository secrets. Without them the workflow signs the APK with a
throwaway key and emits a warning; such a build installs, but it cannot upgrade a build signed
with the real key.

