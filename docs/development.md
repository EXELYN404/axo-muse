# Development

## Requirements

- Node.js 22.21 or newer
- Rust 1.77 or newer (stable) with `cargo`
- A Chromium or Chrome binary (`chromium`, `chromium-browser`, or `google-chrome` on `PATH`,
  or set `AXO_CHROMIUM`) for the Browser tab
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
- `.cache/browser-profile/` — the persistent browser profile
- `workspace/` — files Axo writes, grouped into projects

Delete the directory to reset the engine. Conversations and goals live in the browser's
IndexedDB, so clearing site data resets those.

## Native shells

`src-tauri/` configures the Tauri v2 bundle:

```bash
npx tauri dev            # window pointing at the Vite dev server
npx tauri build          # Windows EXE/MSI and macOS app/DMG from their hosts
npx tauri android build  # Android APK with the same Rust core
```

The shell expects the engine on `http://127.0.0.1:12000`; for a packaged build, start
`axo-server` alongside the app or ship it as a sidecar. Native builds are not produced in this
repository's CI because they need platform SDKs.
