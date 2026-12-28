#!/usr/bin/env bash
# Runs the Axo engine on 12000 and the Vite dev server on 12001.
set -euo pipefail
cd "$(dirname "$0")"

mkdir -p .data/logs

# The account gate talks to the Cloudflare verifier. `.data/worker.env` holds the
# deployed origin and the pinned public key (both public values, gitignored).
if [ -f .data/worker.env ]; then
  set -a
  # shellcheck disable=SC1091
  . .data/worker.env
  set +a
fi
ENGINE_PORT="${AXO_PORT:-12000}"
WEB_PORT="${AXO_WEB_PORT:-12001}"
VOICE_PORT="${AXO_VOICE_PORT:-12002}"
HEALTH="http://127.0.0.1:${ENGINE_PORT}/health"
BIN="axo-rust/target/release/axo-server"
ENGINE_PID=""
VOICE_PID=""

cleanup() {
  if [ -n "$ENGINE_PID" ] && kill -0 "$ENGINE_PID" 2>/dev/null; then
    echo "stopping axo-server ($ENGINE_PID)"
    kill "$ENGINE_PID" 2>/dev/null || true
    wait "$ENGINE_PID" 2>/dev/null || true
  fi
  if [ -n "$VOICE_PID" ] && kill -0 "$VOICE_PID" 2>/dev/null; then
    echo "stopping axo-voice-pipecat ($VOICE_PID)"
    kill "$VOICE_PID" 2>/dev/null || true
    wait "$VOICE_PID" 2>/dev/null || true
  fi
}
trap cleanup EXIT INT TERM

if curl -fsS --max-time 2 "$HEALTH" >/dev/null 2>&1; then
  echo "engine already running on ${ENGINE_PORT}"
else
  if [ ! -x "$BIN" ] || [ "${AXO_REBUILD:-0}" = "1" ]; then
    echo "building axo-server (release)"
    cargo build --release --manifest-path axo-rust/Cargo.toml -p axo-server
  fi
  echo "starting axo-server on ${ENGINE_PORT}"
  AXO_PORT="$ENGINE_PORT" "$BIN" > .data/logs/axo-server.log 2>&1 &
  ENGINE_PID=$!
  for _ in $(seq 1 120); do
    if curl -fsS --max-time 2 "$HEALTH" >/dev/null 2>&1; then
      break
    fi
    if ! kill -0 "$ENGINE_PID" 2>/dev/null; then
      echo "axo-server exited; see .data/logs/axo-server.log" >&2
      tail -n 20 .data/logs/axo-server.log >&2 || true
      exit 1
    fi
    sleep 0.5
  done
fi

if [ -x "axo-voice-pipecat/.venv/bin/python" ]; then
  echo "starting axo-voice-pipecat on ${VOICE_PORT}"
  AXO_VOICE_PORT="$VOICE_PORT" axo-voice-pipecat/.venv/bin/python axo-voice-pipecat/server.py > .data/logs/axo-voice-pipecat.log 2>&1 &
  VOICE_PID=$!
fi

echo "starting vite on ${WEB_PORT}"
AXO_WEB_PORT="$WEB_PORT" npm run dev > .data/logs/vite.log 2>&1 &
VITE_PID=$!

sleep 2
echo
echo "Axo is running"
echo "  engine  http://127.0.0.1:${ENGINE_PORT}/health"
echo "  voice   http://127.0.0.1:${VOICE_PORT}/health"
echo "  web     http://localhost:${WEB_PORT}"
echo "  logs    .data/logs/axo-server.log, .data/logs/vite.log"
echo

wait "$VITE_PID"
