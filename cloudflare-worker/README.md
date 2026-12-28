# Axo license worker

A free-tier Cloudflare Worker that turns a settled Trakteer support into a
signed Axo Pass claim, and (when a BeatAPI key is present) proxies Axo Pro model
traffic.

The Worker is the only component that holds secrets: the Trakteer creator key
and the Ed25519 seed. Clients receive a claim signed over
`device_id|order_id|expires_at` and verify it against a pinned public key, so an
extracted client cannot mint a pass.

## Routes

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/health` | liveness, and which secrets are wired |
| GET | `/public-key` | Ed25519 public key, hex, for `AXO_CLAIM_PUBLIC_KEY` |
| POST | `/verify-trakteer` | `{device_id, order_id?}` → `{ok, claim, public_key}` |
| POST | `/claim` | alias of `/verify-trakteer`, the path `axo-billing` posts to |
| GET | `/claim/status?device_id=` | `{active, order_id, expires_at}` |
| GET | `/v1/models` | BeatAPI Pro proxy, needs `x-axo-claim` |
| POST | `/v1/chat/completions` | BeatAPI Pro proxy, needs `x-axo-claim` |
| POST | `/beatapi/probe` | admin probe of `BEATAPI_KEY`, needs `x-axo-admin` |

`/verify-trakteer` walks the newest five Trakteer pages (25 rows each, so 125
supports), requires the device id inside the support message, requires at least
Rp 40.000, and binds the order to the first device that claims it. A second
device gets `409 already_claimed`.

## Deployment

`deploy.sh` does the whole first run and every redeploy. Export the secrets, run
it, and it creates the KV namespace, pushes the secrets, deploys, checks
`/health`, then pins `AXO_CLAIM_PUBLIC_KEY` and `AXO_VERIFIER_URL` as repository
variables so the release builds carry them:

```bash
cd cloudflare-worker
npm ci
export CLOUDFLARE_API_TOKEN=...      # Workers Scripts:Edit + Workers KV Storage:Edit
export CLOUDFLARE_ACCOUNT_ID=...
export TRAKTEER_API_KEY=...          # creator key from Trakteer
export BEATAPI_KEY=...               # optional, for the Pro proxy
export AXO_CLAIM_SEED=$(openssl rand -hex 32)
./deploy.sh --dry-run                # validates the bundle, needs no token
./deploy.sh
```

`AXO_CLAIM_SEED` may instead be read from `AXO_CLAIM_SEED_FILE`, and
`AXO_ADMIN_TOKEN` is pushed when it is set. Keep the seed somewhere safe: it is
the only key that can mint passes, and a new seed invalidates every pinned
`AXO_CLAIM_PUBLIC_KEY`.

The script prints the deployed origin and the claim public key. Without
`AXO_CLAIM_PUBLIC_KEY` and `AXO_VERIFIER_URL` in the build, the client stays on
the free tier.

## BeatAPI Pro

`BEATAPI_BASE_URL` is a plain var; `BEATAPI_KEY` is a secret:

```bash
npx wrangler secret put BEATAPI_KEY
npx wrangler deploy
curl -s -X POST https://axo-licenses.<account>.workers.dev/beatapi/probe \
  -H "x-axo-admin: $AXO_ADMIN_TOKEN"
```

The probe answers `{ok, status, models, base_url, error?}` and never echoes the
key. While `BEATAPI_KEY` or `BEATAPI_BASE_URL` is empty the proxy answers
`503 beatapi_not_configured`, which is the signal for the client to keep routing
Axo Pro traffic through FreeLLMAPI.

`BEATAPI_BASE_URL` is the API root (`https://api.beatapi.io`); a pasted endpoint
such as `.../v1/usage` is trimmed back to the root automatically.

### Free models only

The proxy never forwards a paid model. `GET /v1/models` returns only ids ending
in `-free`, and `POST /v1/chat/completions` answers
`403 paid_model_blocked` with the allowed list for anything else, before any
upstream call. The token is already scoped to free models upstream, but a
top-up would silently unlock paid ids, so the Worker checks each request rather
than trusting the scope. `/health` reports `beatapi_free_only: true`.

Free models allow one successful request per minute per account, so the proxy
stays a fallback: FreeLLMAPI carries normal traffic.

## Tests

```bash
npm test            # 15 tests: claims, Trakteer paging, 409, 402, proxy gates
npm run typecheck
npm run dry-run     # bundles the Worker without deploying
```

`axo-rust/crates/axo-billing/tests/worker_claim.rs` verifies a signature this
Worker produced with `@noble/ed25519`, so the two implementations stay
byte-compatible.
