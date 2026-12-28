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

## First deployment

```bash
cd cloudflare-worker
npm ci
npx wrangler login                       # once per machine
npx wrangler kv namespace create AXO_LICENSES
# paste the returned id into wrangler.toml -> kv_namespaces.id
npx wrangler secret put TRAKTEER_API_KEY # creator key from Trakteer
npx wrangler secret put AXO_CLAIM_SEED   # openssl rand -hex 32
npx wrangler secret put AXO_ADMIN_TOKEN  # openssl rand -hex 16
npx wrangler deploy
```

Then pin the public half into the client and CI:

```bash
curl -s https://axo-licenses.<account>.workers.dev/public-key
# {"key_id":"axo-claim-1","public_key":"..."}
```

Set `AXO_CLAIM_PUBLIC_KEY` to that hex and `AXO_VERIFIER_URL` to the Worker
origin wherever the engine runs. Without both, the client stays on the free
tier.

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

## Tests

```bash
npm test            # 15 tests: claims, Trakteer paging, 409, 402, proxy gates
npm run typecheck
npm run dry-run     # bundles the Worker without deploying
```

`axo-rust/crates/axo-billing/tests/worker_claim.rs` verifies a signature this
Worker produced with `@noble/ed25519`, so the two implementations stay
byte-compatible.
