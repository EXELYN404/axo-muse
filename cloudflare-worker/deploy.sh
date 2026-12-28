#!/usr/bin/env bash
# Deploys the Axo licence worker and pins its public key into the app builds.
#
# Required in the environment (never in the repo):
#   CLOUDFLARE_API_TOKEN   token with Workers Scripts:Edit + Workers KV Storage:Edit
#   CLOUDFLARE_ACCOUNT_ID  account that owns the worker
#   TRAKTEER_API_KEY       creator key from Trakteer
#   BEATAPI_KEY            BeatAPI key (optional until the proxy is used)
#   AXO_CLAIM_SEED         openssl rand -hex 32, or AXO_CLAIM_SEED_FILE=path
#
# Usage: ./deploy.sh [--dry-run]
set -euo pipefail
cd "$(dirname "$0")"

DRY_RUN=0
[ "${1:-}" = "--dry-run" ] && DRY_RUN=1

die() { echo "error: $*" >&2; exit 1; }
have() { [ -n "${!1:-}" ]; }

if [ -z "${AXO_CLAIM_SEED:-}" ] && have AXO_CLAIM_SEED_FILE; then
  [ -f "$AXO_CLAIM_SEED_FILE" ] || die "AXO_CLAIM_SEED_FILE does not exist"
  AXO_CLAIM_SEED="$(tr -d '[:space:]' < "$AXO_CLAIM_SEED_FILE")"
  export AXO_CLAIM_SEED
fi

if [ "$DRY_RUN" = "1" ]; then
  AXO_CLAIM_SEED="${AXO_CLAIM_SEED:-$(printf '%064d' 0)}"
  npx wrangler deploy --dry-run --outdir /tmp/axo-worker-dry
  echo "dry run ok: config and bundle are valid"
  exit 0
fi

for name in CLOUDFLARE_API_TOKEN CLOUDFLARE_ACCOUNT_ID AXO_CLAIM_SEED TRAKTEER_API_KEY; do
  have "$name" || die "$name is not set"
done
[ "${#AXO_CLAIM_SEED}" = "64" ] || die "AXO_CLAIM_SEED must be 32 bytes as 64 hex characters"

KV_ID="$(grep -oE 'id = "[^"]*"' wrangler.toml | head -1 | cut -d'"' -f2)"
if [ -z "$KV_ID" ] || [ "$KV_ID" = "REPLACE_WITH_KV_NAMESPACE_ID" ]; then
  echo "creating KV namespace AXO_LICENSES"
  OUT="$(npx wrangler kv namespace create AXO_LICENSES 2>&1)"
  KV_ID="$(printf '%s' "$OUT" | grep -oE '[0-9a-f]{32}' | head -1)"
  [ -n "$KV_ID" ] || { printf '%s\n' "$OUT"; die "could not read the new namespace id"; }
  python3 - "$KV_ID" <<'PY'
import re, sys
from pathlib import Path
path = Path("wrangler.toml")
text = path.read_text()
path.write_text(re.sub(r'(binding = "AXO_LICENSES"\nid = ")[^"]*"', rf'\g<1>{sys.argv[1]}"', text))
PY
  echo "AXO_LICENSES -> $KV_ID"
fi

for name in AXO_CLAIM_SEED TRAKTEER_API_KEY BEATAPI_KEY AXO_ADMIN_TOKEN; do
  if have "$name"; then
    printf '%s' "${!name}" | npx wrangler secret put "$name" >/dev/null
    echo "secret set: $name"
  fi
done

npx wrangler deploy

URL="${AXO_WORKER_URL:-}"
if [ -z "$URL" ]; then
  SUBDOMAIN="$(curl -fsS -H "authorization: Bearer $CLOUDFLARE_API_TOKEN" \
    "https://api.cloudflare.com/client/v4/accounts/$CLOUDFLARE_ACCOUNT_ID/workers/subdomain" \
    | python3 -c 'import json,sys; print(json.load(sys.stdin)["result"]["subdomain"])' 2>/dev/null || true)"
  [ -n "$SUBDOMAIN" ] && URL="https://axo-licenses.$SUBDOMAIN.workers.dev"
fi
[ -n "$URL" ] || die "deployed, but the workers.dev URL was not detected; rerun with AXO_WORKER_URL=..."

for attempt in 1 2 3 4 5 6 7 8; do
  if curl -fsS --max-time 10 "$URL/health" >/dev/null; then break; fi
  [ "$attempt" = "8" ] && die "worker deployed but /health did not answer"
  sleep 5
done
PUBLIC_KEY="$(curl -fsS "$URL/public-key" | python3 -c 'import json,sys; print(json.load(sys.stdin)["public_key"])')"
echo "worker live at $URL"
echo "claim public key: $PUBLIC_KEY"

if command -v gh >/dev/null && [ -n "${GITHUB_TOKEN:-}${GH_TOKEN:-}" ]; then
  gh variable set AXO_CLAIM_PUBLIC_KEY --body "$PUBLIC_KEY" >/dev/null
  gh variable set AXO_VERIFIER_URL --body "$URL" >/dev/null
  echo "repo variables set: AXO_CLAIM_PUBLIC_KEY, AXO_VERIFIER_URL"
fi
