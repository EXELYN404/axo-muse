# Axo Pass: claims, the verifier, and web-bundle updates

Axo Pass turns a Trakteer support into thirty days of Pro. The hard part is not
the payment, it is the promise that **one payment unlocks one device** while the
client binary stays something an attacker can read.

## Who holds what

| Holder | Secrets | Purpose |
| --- | --- | --- |
| `axo-billing` (inside the app) | none | verifies an Ed25519 claim, stores it, enforces quotas |
| `axo-claim-verifier` (your server) | `TRAKTEER_API_KEY`, Ed25519 seed | reads Trakteer, binds an order to one device, signs the claim |
| Trakteer | — | the settled support that proves the payment |

The client never sees the Trakteer creator key and never sees a signing key. It
is shipped with one 32-byte **public** key. Everything the client stores is
worthless without a signature from the private half, so editing
`subscription.db` — or copying it to another install — drops that install back
to `free`.

## The flow

```
buyer            app (axo-billing)          verifier                 Trakteer
  |  pays Rp 40.000  |                          |                       |
  |------------------|-------------------------------------------------->|
  |  pastes order id |                          |                       |
  |----------------->| POST /claim              |                       |
  |                  |------------------------->| GET supports?page=1..5 |
  |                  |                          |---------------------->|
  |                  |                          | settled? device in    |
  |                  |                          | message? order free?  |
  |                  |                          | bind order -> device  |
  |                  |<-------------------------| sign device|order|exp |
  |                  | verify Ed25519           |                       |
  |                  | store row, tier = pro    |                       |
```

1. The app shows a device id such as `AXO-8F92-31A4`; the buyer pastes it into
   the Trakteer support message.
2. The app posts `{ order_id_or_email, device_id }` to `AXO_VERIFIER_URL/claim`.
3. The verifier walks the newest five pages of the Trakteer support feed
   (25 rows each, so 125 transactions) until it finds the order.
4. It refuses the claim when the support is unsettled, pays less than
   Rp 40.000, does not mention the device id, or when that order is already
   bound to a different device.
5. It signs `device_id|order_id|expires_at` with Ed25519 and returns the claim.
6. The app verifies the signature against the pinned public key, checks the
   device id and the expiry, and stores the row. Every later read re-verifies
   the same signature.

## Running the verifier

```bash
cargo run -p axo-claim-verifier -- init      # prints the public key to pin
export TRAKTEER_API_KEY=...                  # creator key, never in the repo
cargo run -p axo-claim-verifier -- serve     # 127.0.0.1:12010 by default
```

`init` writes the signing seed to `verifier.key` (mode 0600) next to
`verifier.db`. The public key it prints goes into the client build:

```bash
AXO_CLAIM_PUBLIC_KEY=<64 hex chars> npm run build
```

and, for the engine at runtime:

```bash
AXO_CLAIM_PUBLIC_KEY=<hex> AXO_VERIFIER_URL=https://verify.example/ ./dev-all.sh
```

| Variable | Read by | Meaning |
| --- | --- | --- |
| `TRAKTEER_API_KEY` | verifier | Trakteer creator key; no fallback in source |
| `AXO_VERIFIER_KEY` | verifier | Ed25519 seed as hex; wins over the key file |
| `AXO_VERIFIER_KEY_FILE` | verifier | where the seed lives (default `verifier.key`) |
| `AXO_VERIFIER_DB` | verifier | bindings store (default `verifier.db`) |
| `AXO_VERIFIER_ADDR` | verifier | listen address (default `127.0.0.1:12010`) |
| `AXO_VERIFIER_FIXTURES` | verifier | JSON support array for offline runs |
| `AXO_CLAIM_PUBLIC_KEY` | app | pinned verifier key; a build without it stays free |
| `AXO_VERIFIER_URL` | app | where activation is forwarded |

Rotating the key means running `init` against a fresh key file, pinning the new
public key in the next client build, and keeping the old verifier reachable
until every install has updated. Claims signed by the old key stop verifying in
the new build, so rotate when the pass renewal cycle allows it.

## What this does not stop

A patched client can always pretend to be Pro locally; nothing shipped to a
device can prevent that. What the split does prevent is a **valid** pass being
minted or moved: no key in the binary, no signature in the store that the
client could produce, and one order bound to exactly one device id on the
verifier.

## Web bundle updates

The installer and the APK bake `dist/` into the binary, which an update cannot
rewrite. So `POST /api/updater/apply` stages the release's `axo-web-<version>.zip`
under the workspace, and the engine serves that directory:

| Route | Serves |
| --- | --- |
| `GET /` | the staged `index.html` |
| `GET /assets/*` | hashed assets, `immutable` cache |
| `GET /goals` | `index.html`, so client-side routes still boot |
| `GET /api/updater/active` | `{"serving":"staged"\|"bundled", "version": …}` |

The shell follows it: at boot, and on the update card's Reload button, the UI
asks `/api/updater/active`; when the engine reports `staged` and the document
did not come from the engine, it navigates to `http://127.0.0.1:12000/`. A
staged directory without `index.html` is ignored, so a broken bundle cannot
brick the app — the shell keeps its own assets.

`cargo test -p axo-server --test web_bundle` proves the swap: it stages a zip
exactly the way `apply` does and reads the new `index.html` and `assets/app.js`
back over HTTP.
