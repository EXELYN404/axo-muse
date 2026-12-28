//! Axo Pass license worker.
//!
//! One settled Trakteer support unlocks one device for thirty days. The Worker
//! is the only place that holds the Trakteer creator key and the Ed25519 seed;
//! clients receive a signed claim and verify it against a pinned public key.
//!
//! Routes:
//!   GET  /health                 liveness and which secrets are wired
//!   GET  /public-key             the Ed25519 public half, for CI pinning
//!   POST /verify-trakteer        alias `/claim` used by axo-billing
//!   GET  /claim/status?device_id= is this device still unlocked
//!   GET  /v1/models              BeatAPI Pro proxy (valid claim required)
//!   POST /v1/chat/completions    BeatAPI Pro proxy (valid claim required)
//!   POST /beatapi/probe          admin check of BEATAPI_KEY validity

import { beatapiBase, beatapiConfigured, freeModelIds, isFreeModel, paidModelIds, probeKey } from "./beatapi";
import { publicKeyHex, seedFrom, signClaim, verifyClaim, type Claim } from "./claims";
import { amountIdr, bindsDevice, findSupport, isSettled, normalize } from "./trakteer";

export interface Env {
  AXO_LICENSES: KVNamespace;
  TRAKTEER_API_KEY?: string;
  AXO_CLAIM_SEED?: string;
  AXO_CLAIM_KEY_ID?: string;
  PRICE_IDR?: string;
  PASS_DAYS?: string;
  MAX_PAGES?: string;
  PAGE_SIZE?: string;
  BEATAPI_KEY?: string;
  BEATAPI_BASE_URL?: string;
  AXO_ADMIN_TOKEN?: string;
}

const CORS = {
  "access-control-allow-origin": "*",
  "access-control-allow-methods": "GET,POST,OPTIONS",
  "access-control-allow-headers": "content-type,x-axo-claim,x-axo-admin",
  "access-control-max-age": "86400",
};

function json(data: unknown, status = 200): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: { "content-type": "application/json; charset=utf-8", ...CORS },
  });
}

function fail(status: number, code: string, error: string): Response {
  return json({ error, code }, status);
}

function number(value: string | undefined, fallback: number): number {
  const parsed = Number(value);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : fallback;
}

async function readJson<T>(request: Request): Promise<T | null> {
  try {
    return (await request.json()) as T;
  } catch {
    return null;
  }
}

function claimFromHeader(value: string | null): Claim | null {
  if (!value) return null;
  try {
    const decoded = atob(value.replace(/-/g, "+").replace(/_/g, "/"));
    return JSON.parse(decoded) as Claim;
  } catch {
    return null;
  }
}

async function requireClaim(request: Request, env: Env): Promise<Claim | null> {
  const claim = claimFromHeader(request.headers.get("x-axo-claim"));
  if (!claim) return null;
  const seed = seedFrom(env);
  if (!seed) return null;
  const key = await publicKeyHex(seed);
  const now = Math.floor(Date.now() / 1000);
  return (await verifyClaim(claim, key, now)) ? claim : null;
}

type VerifyBody = { device_id?: string; order_id?: string; order_id_or_email?: string };

async function verifyTrakteer(request: Request, env: Env): Promise<Response> {
  const body = await readJson<VerifyBody>(request);
  const deviceId = (body?.device_id ?? "").trim();
  if (normalize(deviceId).length < 6) {
    return fail(400, "device_required", "send the device id Axo shows in Settings");
  }
  const query = (body?.order_id_or_email ?? body?.order_id ?? "").trim() || deviceId;
  const trakteerKey = env.TRAKTEER_API_KEY?.trim();
  if (!trakteerKey) {
    return fail(503, "trakteer_not_configured", "TRAKTEER_API_KEY is not set on the Worker");
  }
  const seed = seedFrom(env);
  if (!seed) {
    return fail(503, "claim_key_not_configured", "AXO_CLAIM_SEED is not set on the Worker");
  }

  let support;
  try {
    support = await findSupport(trakteerKey, query, {
      maxPages: number(env.MAX_PAGES, 5),
      pageSize: number(env.PAGE_SIZE, 25),
    });
  } catch (error) {
    return fail(502, "trakteer_unreachable", error instanceof Error ? error.message : String(error));
  }
  if (!support) {
    return fail(404, "not_found", "no Trakteer support matches that order id or email");
  }
  const orderId = support.order_id?.trim() || `trakteer-${support.id}`;
  const claimKey = `claim:${orderId}`;
  const now = Math.floor(Date.now() / 1000);
  // One order, one device: this is checked before anything else so a copied
  // order id can never unlock a second install, whatever the message says.
  const existing = await env.AXO_LICENSES.get<{ device_id: string; expires_at: number }>(
    claimKey,
    "json",
  );
  if (existing && existing.device_id !== deviceId) {
    return fail(
      409,
      "already_claimed",
      "this order already unlocked another device; contact support to move it",
    );
  }
  if (!bindsDevice(support, deviceId)) {
    return fail(
      422,
      "device_missing",
      "put the device id from Settings in the Trakteer support message, then try again",
    );
  }
  if (!isSettled(support)) {
    return fail(402, "unsettled", `this support is ${support.status}, not settled`);
  }
  const price = number(env.PRICE_IDR, 40_000);
  const amount = amountIdr(support);
  if (amount < price) {
    return fail(402, "amount_too_low", `Axo Pro needs at least Rp ${price}, this paid ${amount}`);
  }
  const days = number(env.PASS_DAYS, 30);
  const expiresAt = existing?.expires_at && existing.expires_at > now
    ? existing.expires_at
    : now + days * 86_400;

  const claim = await signClaim(seed, {
    device_id: deviceId,
    order_id: orderId,
    expires_at: expiresAt,
    amount_idr: amount,
    supporter_email: support.email,
    key_id: env.AXO_CLAIM_KEY_ID?.trim() || "axo-claim-1",
  });
  await env.AXO_LICENSES.put(
    claimKey,
    JSON.stringify({ device_id: deviceId, expires_at: expiresAt, amount_idr: amount }),
  );
  await env.AXO_LICENSES.put(
    `device:${normalize(deviceId)}`,
    JSON.stringify({ order_id: orderId, expires_at: expiresAt }),
    { expirationTtl: Math.max(60, expiresAt - now + 86_400) },
  );

  return json({ ok: true, claim, public_key: await publicKeyHex(seed) });
}

async function claimStatus(request: Request, env: Env): Promise<Response> {
  const deviceId = new URL(request.url).searchParams.get("device_id") ?? "";
  if (!normalize(deviceId)) return fail(400, "device_required", "device_id is required");
  const record = await env.AXO_LICENSES.get<{ order_id: string; expires_at: number }>(
    `device:${normalize(deviceId)}`,
    "json",
  );
  const now = Math.floor(Date.now() / 1000);
  if (!record || record.expires_at <= now) {
    return json({ active: false, device_id: deviceId });
  }
  return json({
    active: true,
    device_id: deviceId,
    order_id: record.order_id,
    expires_at: record.expires_at,
  });
}

function withCors(headers: Headers): Headers {
  for (const [key, value] of Object.entries(CORS)) headers.set(key, value);
  return headers;
}

async function callBeatapi(env: Env, path: string, init: RequestInit): Promise<Response> {
  const headers = new Headers(init.headers);
  headers.set("authorization", `Bearer ${env.BEATAPI_KEY?.trim()}`);
  headers.delete("x-axo-claim");
  headers.delete("host");
  return fetch(`${beatapiBase(env)}${path}`, { ...init, headers });
}

async function listModels(env: Env): Promise<{ ok: boolean; ids: string[]; paid: string[]; payload: unknown }> {
  try {
    const response = await callBeatapi(env, "/v1/models", {
      method: "GET",
      headers: { accept: "application/json" },
    });
    const payload = (await response.json()) as unknown;
    return { ok: response.ok, ids: freeModelIds(payload), paid: paidModelIds(payload), payload };
  } catch {
    return { ok: false, ids: [], paid: [], payload: null };
  }
}

/**
 * Only free models reach the person's chat. The token is already scoped to them
 * upstream, but a top-up would silently unlock paid ids, so the Worker checks
 * every request instead of trusting the scope.
 */
async function proxyBeatapi(request: Request, env: Env, path: string): Promise<Response> {
  if (!beatapiConfigured(env)) {
    return fail(
      503,
      "beatapi_not_configured",
      "Axo Pro routing falls back to FreeLLMAPI until BEATAPI_KEY and BEATAPI_BASE_URL are set",
    );
  }
  if (!(await requireClaim(request, env))) {
    return fail(401, "claim_required", "send a valid Axo Pro claim in x-axo-claim");
  }

  if (path === "/v1/models") {
    const models = await listModels(env);
    if (!models.ok) {
      return fail(502, "beatapi_unreachable", "BeatAPI did not answer the model list");
    }
    const payload = models.payload as { data?: unknown[] } | null;
    const free = Array.isArray(payload?.data)
      ? payload.data.filter((row) => isFreeModel((row as { id?: unknown })?.id))
      : [];
    return json({ object: "list", data: free, free_only: true });
  }

  const body = await request.text();
  let parsed: { model?: unknown } | null = null;
  try {
    parsed = body ? (JSON.parse(body) as { model?: unknown }) : null;
  } catch {
    return fail(400, "bad_request", "the chat body is not valid JSON");
  }
  const model = typeof parsed?.model === "string" ? parsed.model.trim() : "";
  if (!model) return fail(400, "model_required", "name a model in the chat body");
  if (!isFreeModel(model)) {
    const models = await listModels(env);
    const allowed = models.ids.join(", ") || "deepseek-v4.1-flash-free";
    return fail(
      403,
      "paid_model_blocked",
      `Axo only routes free models on BeatAPI. Use one of: ${allowed}`,
    );
  }

  const response = await callBeatapi(env, "/v1/chat/completions", {
    method: "POST",
    headers: { "content-type": "application/json", accept: "text/event-stream, application/json" },
    body,
  });
  const out = withCors(new Headers(response.headers));
  return new Response(response.body, { status: response.status, headers: out });
}

async function beatapiProbe(request: Request, env: Env): Promise<Response> {
  const admin = env.AXO_ADMIN_TOKEN?.trim();
  if (!admin) return fail(503, "admin_disabled", "AXO_ADMIN_TOKEN is not set");
  if (request.headers.get("x-axo-admin") !== admin) {
    return fail(401, "admin_required", "send the admin token in x-axo-admin");
  }
  const base = beatapiBase(env);
  const key = env.BEATAPI_KEY?.trim();
  if (!base || !key) {
    return fail(503, "beatapi_not_configured", "set BEATAPI_BASE_URL and BEATAPI_KEY first");
  }
  return json(await probeKey(base, key));
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    if (request.method === "OPTIONS") return new Response(null, { status: 204, headers: CORS });
    const { pathname } = new URL(request.url);
    const route = pathname.replace(/\/+$/, "") || "/";

    if (route === "/" || route === "/health") {
      return json({
        ok: true,
        service: "axo-licenses",
        key_id: env.AXO_CLAIM_KEY_ID?.trim() || "axo-claim-1",
        verifier: Boolean(seedFrom(env)),
        trakteer: Boolean(env.TRAKTEER_API_KEY?.trim()),
        beatapi: beatapiConfigured(env),
        beatapi_free_only: true,
      });
    }
    if (route === "/public-key") {
      const seed = seedFrom(env);
      if (!seed) return fail(503, "claim_key_not_configured", "AXO_CLAIM_SEED is not set");
      return json({
        key_id: env.AXO_CLAIM_KEY_ID?.trim() || "axo-claim-1",
        public_key: await publicKeyHex(seed),
      });
    }
    if (route === "/verify-trakteer" || route === "/claim") {
      if (request.method !== "POST") return fail(405, "method_not_allowed", "use POST");
      return verifyTrakteer(request, env);
    }
    if (route === "/claim/status") return claimStatus(request, env);
    if (route === "/v1/models" || route === "/v1/chat/completions") {
      return proxyBeatapi(request, env, route);
    }
    if (route === "/beatapi/probe") {
      if (request.method !== "POST") return fail(405, "method_not_allowed", "use POST");
      return beatapiProbe(request, env);
    }
    return fail(404, "not_found", `no route for ${route}`);
  },
};
