//! Axo Pass license worker.
//!
//! One settled Trakteer support unlocks one device for thirty days. The Worker
//! is the only place that holds the Trakteer creator key and the Ed25519 seed;
//! clients receive a signed claim and verify it against a pinned public key.
//!
//! Routes:
//!   GET  /health                 liveness and which secrets are wired
//!   GET  /public-key             the Ed25519 public half, for CI pinning
//!   POST /auth/register          create an account and a session
//!   POST /auth/login             sign in, enforce the two-device ceiling
//!   POST /auth/logout            drop a session and free its device slot
//!   GET  /auth/me?session_token= the account behind a session
//!   POST /admin/grant-pro        support-only Pro grant (admin token)
//!   POST /verify-trakteer        alias `/claim` used by axo-billing
//!   GET  /claim/status?device_id= is this device still unlocked
//!   GET  /v1/models              BeatAPI Pro proxy (valid claim required)
//!   POST /v1/chat/completions    BeatAPI Pro proxy (valid claim required)
//!   POST /beatapi/probe          admin check of BEATAPI_KEY validity

import {
  MAX_DEVICES,
  SESSION_TTL_SECONDS,
  accountKey,
  admitDevice,
  deviceValid,
  effectiveTier,
  hashPassword,
  newAccountId,
  normalizeEmail,
  publicAccount,
  randomToken,
  sessionKey,
  validEmail,
  verifyPassword,
  type Account,
  type Device,
  type Session,
} from "./auth";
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

type VerifyBody = {
  device_id?: string;
  order_id?: string;
  order_id_or_email?: string;
  session_token?: string;
  email?: string;
  replace_oldest_device?: boolean;
};

type ClaimRecord = {
  device_id?: string;
  account?: string;
  expires_at: number;
  amount_idr?: number;
};

type RegisterBody = {
  name?: string;
  email?: string;
  password?: string;
  device_id?: string;
  device_name?: string;
};

type LoginBody = {
  email?: string;
  password?: string;
  device_id?: string;
  device_name?: string;
  replace_oldest_device?: boolean;
};

type LogoutBody = { session_token?: string; device_id?: string };

async function accountForSession(
  env: Env,
  token: string | undefined,
): Promise<{ account: Account; session: Session } | null> {
  const clean = (token ?? "").trim();
  if (!clean) return null;
  const session = await env.AXO_LICENSES.get<Session>(sessionKey(clean), "json");
  if (!session) return null;
  const account = await env.AXO_LICENSES.get<Account>(accountKey(session.email), "json");
  if (!account) return null;
  return { account, session };
}

/**
 * Mints the per-device certificate. The payload is the same
 * `device_id|order_id|expires_at` triple the legacy claim used, so the Rust
 * client keeps verifying it with the one pinned public key.
 */
async function issueClaim(
  env: Env,
  account: Account,
  deviceId: string,
  now: number,
): Promise<Claim | null> {
  const seed = seedFrom(env);
  const expiresAt = account.expires_at ?? 0;
  if (!seed || !account.order_id || expiresAt <= now) return null;
  const claim = await signClaim(seed, {
    device_id: deviceId,
    order_id: account.order_id,
    expires_at: expiresAt,
    amount_idr: account.amount_idr || number(env.PRICE_IDR, 40_000),
    supporter_email: account.email,
    key_id: env.AXO_CLAIM_KEY_ID?.trim() || "axo-claim-1",
  });
  await env.AXO_LICENSES.put(
    `device:${normalize(deviceId)}`,
    JSON.stringify({ order_id: account.order_id, expires_at: expiresAt, account: account.email }),
    { expirationTtl: Math.max(60, expiresAt - now + 86_400) },
  );
  return claim;
}

function deviceList(devices: Device[]) {
  return [...devices]
    .sort((left, right) => left.last_seen - right.last_seen)
    .map((device) => ({ device_id: device.device_id, last_seen: device.last_seen }));
}

async function startSession(env: Env, email: string, deviceId: string, now: number): Promise<string> {
  const token = randomToken();
  const session: Session = { email, device_id: deviceId, created_at: now };
  await env.AXO_LICENSES.put(sessionKey(token), JSON.stringify(session), {
    expirationTtl: SESSION_TTL_SECONDS,
  });
  return token;
}

async function register(request: Request, env: Env): Promise<Response> {
  const body = await readJson<RegisterBody>(request);
  const name = (body?.name ?? "").trim();
  const email = normalizeEmail(body?.email ?? "");
  const password = body?.password ?? "";
  const deviceId = (body?.device_id ?? "").trim();
  if (name.length < 2 || name.length > 80) {
    return fail(400, "NAME_INVALID", "write your name, at least two characters");
  }
  if (!validEmail(email)) return fail(400, "EMAIL_INVALID", "that email address is not valid");
  if (password.length < 6) {
    return fail(400, "PASSWORD_SHORT", "use a password of at least six characters");
  }
  if (!deviceValid(deviceId)) {
    return fail(400, "device_required", "send the device id Axo shows in Settings");
  }
  const key = accountKey(email);
  if (await env.AXO_LICENSES.get<Account>(key, "json")) {
    return fail(409, "EMAIL_TAKEN", "an account already uses this email; sign in instead");
  }
  const now = Math.floor(Date.now() / 1000);
  const account: Account = {
    id: newAccountId(),
    name,
    email,
    password: await hashPassword(password),
    created_at: now,
    tier: "free",
    expires_at: null,
    order_id: null,
    amount_idr: 0,
    devices: [],
  };
  admitDevice(account, deviceId, now, false, (body?.device_name ?? "").trim() || null);
  await env.AXO_LICENSES.put(key, JSON.stringify(account));
  const token = await startSession(env, email, deviceId, now);
  const summary = publicAccount(account, now);
  return json({
    ok: true,
    session_token: token,
    user: { name: account.name, email: account.email, created_at: account.created_at },
    subscription: { tier: summary.tier, expires_at: account.expires_at, order_id: account.order_id },
    account: summary,
    claim: null,
    public_key: null,
  });
}

const LOGIN_FAIL_LIMIT = 8;
const LOGIN_FAIL_WINDOW = 600;

/**
 * A password guess costs a PBKDF2 run, but a bot can still try in parallel.
 * Counting misses per email in KV keeps the cost of guessing bounded without
 * ever locking a person out for good: the counter expires on its own.
 */
async function loginBlocked(env: Env, email: string): Promise<boolean> {
  const raw = await env.AXO_LICENSES.get(`fail:${email}`);
  return Number(raw ?? "0") >= LOGIN_FAIL_LIMIT;
}

async function noteLoginFailure(env: Env, email: string): Promise<void> {
  const raw = await env.AXO_LICENSES.get(`fail:${email}`);
  const next = (Number(raw ?? "0") || 0) + 1;
  await env.AXO_LICENSES.put(`fail:${email}`, String(next), {
    expirationTtl: LOGIN_FAIL_WINDOW,
  });
}

async function login(request: Request, env: Env): Promise<Response> {
  const body = await readJson<LoginBody>(request);
  const email = normalizeEmail(body?.email ?? "");
  const password = body?.password ?? "";
  const deviceId = (body?.device_id ?? "").trim();
  if (!validEmail(email) || !password) {
    return fail(401, "INVALID_CREDENTIALS", "email or password is wrong");
  }
  if (!deviceValid(deviceId)) {
    return fail(400, "device_required", "send the device id Axo shows in Settings");
  }
  if (await loginBlocked(env, email)) {
    return json(
      {
        error: "too many wrong passwords; wait ten minutes and try again",
        code: "TOO_MANY_ATTEMPTS",
      },
      429,
    );
  }
  const account = await env.AXO_LICENSES.get<Account>(accountKey(email), "json");
  if (!account || !(await verifyPassword(password, account.password))) {
    await noteLoginFailure(env, email);
    return fail(401, "INVALID_CREDENTIALS", "email or password is wrong");
  }
  await env.AXO_LICENSES.delete(`fail:${email}`);
  const now = Math.floor(Date.now() / 1000);
  const outcome = admitDevice(
    account,
    deviceId,
    now,
    Boolean(body?.replace_oldest_device),
    (body?.device_name ?? "").trim() || null,
  );
  if (!outcome.ok) {
    return json(
      {
        error: `Axo Pro runs on ${MAX_DEVICES} devices at once. Replace the oldest one to keep going.`,
        code: "DEVICE_LIMIT_REACHED",
        devices: deviceList(outcome.devices),
        max_devices: MAX_DEVICES,
      },
      409,
    );
  }
  const claim = await issueClaim(env, account, deviceId, now);
  await env.AXO_LICENSES.put(accountKey(email), JSON.stringify(account));
  const token = await startSession(env, email, deviceId, now);
  const summary = publicAccount(account, now);
  return json({
    ok: true,
    session_token: token,
    user: { name: account.name, email: account.email, created_at: account.created_at },
    subscription: { tier: summary.tier, expires_at: account.expires_at, order_id: account.order_id },
    account: summary,
    claim,
    public_key: claim ? await publicKeyHex(seedFrom(env)!) : null,
    replaced_device: outcome.replaced,
  });
}

async function logout(request: Request, env: Env): Promise<Response> {
  const body = await readJson<LogoutBody>(request);
  const token = (body?.session_token ?? "").trim();
  const found = await accountForSession(env, token);
  if (token) await env.AXO_LICENSES.delete(sessionKey(token));
  if (found) {
    const { account } = found;
    const deviceId = (body?.device_id ?? found.session.device_id).trim();
    account.devices = account.devices.filter((device) => device.device_id !== deviceId);
    await env.AXO_LICENSES.put(accountKey(account.email), JSON.stringify(account));
  }
  return json({ ok: true });
}

type GrantBody = { email?: string; days?: number; order_id?: string };

/**
 * Support tooling: marks an account Pro after a payment taken outside Trakteer
 * (a bank transfer, a manual refund fix). Guarded by `AXO_ADMIN_TOKEN`, which
 * never ships to a client, and it only writes the account record — the claim
 * itself is still signed on the next sign-in.
 */
async function adminGrantPro(request: Request, env: Env): Promise<Response> {
  const admin = env.AXO_ADMIN_TOKEN?.trim();
  if (!admin) return fail(503, "admin_disabled", "AXO_ADMIN_TOKEN is not set");
  if (request.headers.get("x-axo-admin") !== admin) {
    return fail(401, "admin_required", "send the admin token in x-axo-admin");
  }
  const body = await readJson<GrantBody>(request);
  const email = normalizeEmail(body?.email ?? "");
  const account = email
    ? await env.AXO_LICENSES.get<Account>(accountKey(email), "json")
    : null;
  if (!account) return fail(404, "account_not_found", "no Axo account uses that email");
  const now = Math.floor(Date.now() / 1000);
  const days = Number(body?.days) > 0 ? Number(body?.days) : number(env.PASS_DAYS, 30);
  const base = account.expires_at && account.expires_at > now ? account.expires_at : now;
  account.tier = "pro";
  account.expires_at = base + days * 86_400;
  account.order_id = (body?.order_id ?? "").trim() || `admin-${now}`;
  account.amount_idr = Math.max(account.amount_idr || 0, number(env.PRICE_IDR, 40_000));
  await env.AXO_LICENSES.put(accountKey(account.email), JSON.stringify(account));
  return json({ ok: true, account: publicAccount(account, now) });
}

async function me(request: Request, env: Env): Promise<Response> {
  const token = new URL(request.url).searchParams.get("session_token") ?? "";
  const found = await accountForSession(env, token);
  if (!found) return fail(401, "SESSION_INVALID", "sign in again");
  const now = Math.floor(Date.now() / 1000);
  return json({ ok: true, authenticated: true, account: publicAccount(found.account, now) });
}

async function verifyTrakteer(request: Request, env: Env): Promise<Response> {
  const body = await readJson<VerifyBody>(request);
  const deviceId = (body?.device_id ?? "").trim();
  if (normalize(deviceId).length < 6) {
    return fail(400, "device_required", "send the device id Axo shows in Settings");
  }
  const trakteerKey = env.TRAKTEER_API_KEY?.trim();
  if (!trakteerKey) {
    return fail(503, "trakteer_not_configured", "TRAKTEER_API_KEY is not set on the Worker");
  }
  const seed = seedFrom(env);
  if (!seed) {
    return fail(503, "claim_key_not_configured", "AXO_CLAIM_SEED is not set on the Worker");
  }

  // An account claim is what makes Pro follow the person to their second
  // device, so resolve it before anything else.
  const signedIn = await accountForSession(env, body?.session_token);
  const accountEmail = signedIn?.account.email ?? normalizeEmail(body?.email ?? "");
  const account = signedIn?.account
    ?? (accountEmail
      ? await env.AXO_LICENSES.get<Account>(accountKey(accountEmail), "json")
      : null);
  if (accountEmail && !account) {
    return fail(404, "account_not_found", "no Axo account uses that email");
  }

  const query = (body?.order_id_or_email ?? body?.order_id ?? "").trim()
    || account?.email
    || deviceId;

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
  const existing = await env.AXO_LICENSES.get<ClaimRecord>(claimKey, "json");

  // One order, one owner: an order already bound to an account cannot be
  // replayed by another account or by a bare device.
  if (existing?.account && existing.account !== account?.email) {
    return fail(
      409,
      "already_claimed",
      "this order already unlocked another Axo account; contact support to move it",
    );
  }
  if (existing && !existing.account && existing.device_id !== deviceId) {
    return fail(
      409,
      "already_claimed",
      "this order already unlocked another device; contact support to move it",
    );
  }

  const ownsSupport = account
    ? bindsDevice(support, deviceId)
      || (support.email !== null && normalize(support.email) === normalize(account.email))
    : bindsDevice(support, deviceId);
  if (!ownsSupport) {
    return fail(
      422,
      "device_missing",
      account
        ? "pay with the email of this Axo account, or put the device id from Settings in the support message"
        : "put the device id from Settings in the Trakteer support message, then try again",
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

  if (account) {
    const outcome = admitDevice(
      account,
      deviceId,
      now,
      Boolean(body?.replace_oldest_device),
      null,
    );
    if (!outcome.ok) {
      return json(
        {
          error: `Axo Pro runs on ${MAX_DEVICES} devices at once. Replace the oldest one to keep going.`,
          code: "DEVICE_LIMIT_REACHED",
          devices: deviceList(outcome.devices),
          max_devices: MAX_DEVICES,
        },
        409,
      );
    }
    const base = account.expires_at && account.expires_at > now ? account.expires_at : now;
    account.tier = "pro";
    account.expires_at = base + days * 86_400;
    account.order_id = orderId;
    account.amount_idr = Math.max(account.amount_idr || 0, amount);
    await env.AXO_LICENSES.put(accountKey(account.email), JSON.stringify(account));
    const claim = await issueClaim(env, account, deviceId, now);
    await env.AXO_LICENSES.put(
      claimKey,
      JSON.stringify({ account: account.email, device_id: deviceId, expires_at: account.expires_at, amount_idr: amount }),
    );
    return json({
      ok: true,
      claim,
      public_key: await publicKeyHex(seed),
      account: publicAccount(account, now),
    });
  }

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
        accounts: true,
        max_devices: MAX_DEVICES,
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
    if (route === "/auth/register") {
      if (request.method !== "POST") return fail(405, "method_not_allowed", "use POST");
      return register(request, env);
    }
    if (route === "/auth/login") {
      if (request.method !== "POST") return fail(405, "method_not_allowed", "use POST");
      return login(request, env);
    }
    if (route === "/auth/logout") {
      if (request.method !== "POST") return fail(405, "method_not_allowed", "use POST");
      return logout(request, env);
    }
    if (route === "/auth/me") return me(request, env);
    if (route === "/admin/grant-pro") {
      if (request.method !== "POST") return fail(405, "method_not_allowed", "use POST");
      return adminGrantPro(request, env);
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
