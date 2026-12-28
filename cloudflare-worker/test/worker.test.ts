import { describe, expect, it } from "vitest";
import worker, { type Env } from "../src/index";
import { publicKeyHex, signClaim, verifyClaim } from "../src/claims";
import { findSupport, parseSupports, pageDecision } from "../src/trakteer";
import { beatapiBase, freeModelIds, isFreeModel, paidModelIds, probeKey } from "../src/beatapi";

const SEED = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
const DEVICE = "AXO-7F3C-21B9";

class FakeKv {
  store = new Map<string, string>();
  async get<T>(key: string, type?: string): Promise<T | string | null> {
    const value = this.store.get(key);
    if (value === undefined) return null;
    return type === "json" ? (JSON.parse(value) as T) : value;
  }
  async put(key: string, value: string): Promise<void> {
    this.store.set(key, value);
  }
  async delete(key: string): Promise<void> {
    this.store.delete(key);
  }
}

function supportRow(overrides: Record<string, unknown> = {}) {
  return {
    id: "sup-1",
    order_id: "TRK-2026-0001",
    supporter_email: "buyer@example.com",
    supporter_message: `Axo device ${DEVICE}`,
    quantity: 8,
    price: 5000,
    total: 40000,
    status: "success",
    ...overrides,
  };
}

function mockTrakteer(pages: Record<number, unknown[]>) {
  return (async (input: RequestInfo | URL) => {
    const url = new URL(String(input));
    const page = Number(url.searchParams.get("page") ?? "1");
    expect(url.searchParams.get("limit")).toBe("25");
    const rows = pages[page] ?? [];
    return new Response(JSON.stringify({ result: { supports: rows } }), { status: 200 });
  }) as typeof fetch;
}

async function activeClaim(): Promise<string> {
  const seed = Uint8Array.from(Buffer.from(SEED, "hex"));
  const claim = await signClaim(seed, {
    device_id: DEVICE,
    order_id: "TRK-2026-0001",
    expires_at: Math.floor(Date.now() / 1000) + 3600,
    amount_idr: 40000,
    key_id: "axo-claim-1",
    supporter_email: null,
  } as never);
  return Buffer.from(JSON.stringify(claim)).toString("base64");
}

function envWith(overrides: Partial<Env> = {}): Env {
  return {
    AXO_LICENSES: new FakeKv() as unknown as KVNamespace,
    TRAKTEER_API_KEY: "creator-key",
    AXO_CLAIM_SEED: SEED,
    AXO_CLAIM_KEY_ID: "axo-claim-1",
    PRICE_IDR: "40000",
    PASS_DAYS: "30",
    MAX_PAGES: "5",
    PAGE_SIZE: "25",
    BEATAPI_BASE_URL: "",
    ...overrides,
  };
}

function post(path: string, body: unknown, headers: Record<string, string> = {}) {
  return new Request(`https://axo.test${path}`, {
    method: "POST",
    headers: { "content-type": "application/json", ...headers },
    body: JSON.stringify(body),
  });
}

describe("claims", () => {
  it("signs the same payload axo-billing verifies", async () => {
    const seed = Uint8Array.from(Buffer.from(SEED, "hex"));
    const claim = await signClaim(seed, {
      device_id: DEVICE,
      order_id: "TRK-1",
      expires_at: 1_900_000_000,
      amount_idr: 40_000,
      supporter_email: null,
      key_id: "axo-claim-1",
    });
    expect(claim.signature).toHaveLength(128);
    const key = await publicKeyHex(seed);
    expect(await verifyClaim(claim, key, 1_800_000_000)).toBe(true);
    expect(await verifyClaim(claim, key, 1_900_000_001)).toBe(false);
    const tampered = { ...claim, order_id: "TRK-2" };
    expect(await verifyClaim(tampered, key, 1_800_000_000)).toBe(false);
  });
});

describe("trakteer", () => {
  it("reads the nested result.supports payload and computes the amount", () => {
    const rows = parseSupports({
      status: true,
      status_code: 200,
      result: { data: [supportRow()], meta: { pagination: { total: 1 } } },
    });
    expect(rows).toHaveLength(1);
    expect(rows[0]?.order_id).toBe("TRK-2026-0001");
    expect(rows[0]?.total).toBe(40000);
  });

  it("reads the shape the live API returns", () => {
    const rows = parseSupports({
      status: true,
      status_code: 200,
      result: { data: [supportRow()], meta: { pagination: { total: 1, per_page: 25 } } },
    });
    expect(rows).toHaveLength(1);
    expect(rows[0]?.total).toBe(40000);
  });

  it("keeps walking pages until the support appears", async () => {
    const fetchImpl = mockTrakteer({
      1: Array.from({ length: 25 }, (_, index) => supportRow({ id: `a${index}`, order_id: `X${index}`, supporter_message: "no device here" })),
      2: Array.from({ length: 25 }, (_, index) => supportRow({ id: `b${index}`, order_id: `Y${index}`, supporter_message: "still nothing" })),
      3: [supportRow()],
    });
    const found = await findSupport("key", "TRK-2026-0001", {
      maxPages: 5,
      pageSize: 25,
      fetchImpl,
    });
    expect(found?.id).toBe("sup-1");
  });

  it("stops when a page comes back short", () => {
    const rows = parseSupports({ result: { supports: [supportRow()] } });
    expect(pageDecision(rows, "missing", 25)).toEqual({ stop: true });
  });
});

describe("verify-trakteer", () => {
  it("issues a claim a client can verify", async () => {
    const env = envWith();
    const original = globalThis.fetch;
    globalThis.fetch = mockTrakteer({ 1: [supportRow()] });
    try {
      const response = await worker.fetch(post("/verify-trakteer", { device_id: DEVICE, order_id: "TRK-2026-0001" }), env);
      expect(response.status).toBe(200);
      const payload = (await response.json()) as {
        claim: { signature: string; expires_at: number; amount_idr: number };
        public_key: string;
      };
      expect(payload.claim.amount_idr).toBe(40000);
      expect(payload.claim.expires_at).toBeGreaterThan(Math.floor(Date.now() / 1000));
      const seed = Uint8Array.from(Buffer.from(SEED, "hex"));
      expect(payload.public_key).toBe(await publicKeyHex(seed));
      expect(
        await verifyClaim(
          { ...payload.claim, device_id: DEVICE, order_id: "TRK-2026-0001", supporter_email: null, key_id: "axo-claim-1" } as never,
          payload.public_key,
          Math.floor(Date.now() / 1000),
        ),
      ).toBe(true);
    } finally {
      globalThis.fetch = original;
    }
  });

  it("answers the /claim alias axo-billing posts to", async () => {
    const env = envWith();
    const original = globalThis.fetch;
    globalThis.fetch = mockTrakteer({ 1: [supportRow()] });
    try {
      const response = await worker.fetch(
        post("/claim", { device_id: DEVICE, order_id_or_email: "buyer@example.com" }),
        env,
      );
      expect(response.status).toBe(200);
      const payload = (await response.json()) as { ok: boolean };
      expect(payload.ok).toBe(true);
    } finally {
      globalThis.fetch = original;
    }
  });

  it("refuses an amount below Rp 40.000", async () => {
    const env = envWith();
    const original = globalThis.fetch;
    globalThis.fetch = mockTrakteer({ 1: [supportRow({ quantity: 4, total: 20000 })] });
    try {
      const response = await worker.fetch(post("/verify-trakteer", { device_id: DEVICE }), env);
      expect(response.status).toBe(402);
      expect(((await response.json()) as { code: string }).code).toBe("amount_too_low");
    } finally {
      globalThis.fetch = original;
    }
  });

  it("refuses a support message without the device id", async () => {
    const env = envWith();
    const original = globalThis.fetch;
    globalThis.fetch = mockTrakteer({ 1: [supportRow({ supporter_message: "thanks!" })] });
    try {
      const response = await worker.fetch(
        post("/verify-trakteer", { device_id: DEVICE, order_id: "TRK-2026-0001" }),
        env,
      );
      expect(response.status).toBe(422);
      expect(((await response.json()) as { code: string }).code).toBe("device_missing");
    } finally {
      globalThis.fetch = original;
    }
  });

  it("refuses an unsettled support", async () => {
    const env = envWith();
    const original = globalThis.fetch;
    globalThis.fetch = mockTrakteer({ 1: [supportRow({ status: "pending" })] });
    try {
      const response = await worker.fetch(post("/verify-trakteer", { device_id: DEVICE }), env);
      expect(response.status).toBe(402);
      expect(((await response.json()) as { code: string }).code).toBe("unsettled");
    } finally {
      globalThis.fetch = original;
    }
  });

  it("keeps one order bound to the first device and answers 409 after that", async () => {
    const env = envWith();
    const original = globalThis.fetch;
    globalThis.fetch = mockTrakteer({ 1: [supportRow()] });
    try {
      const first = await worker.fetch(post("/verify-trakteer", { device_id: DEVICE }), env);
      expect(first.status).toBe(200);
      const second = await worker.fetch(
        post("/verify-trakteer", { device_id: "AXO-OTHER-9", order_id: "TRK-2026-0001" }),
        env,
      );
      expect(second.status).toBe(409);
      expect(((await second.json()) as { code: string }).code).toBe("already_claimed");
      const again = await worker.fetch(post("/verify-trakteer", { device_id: DEVICE }), env);
      expect(again.status).toBe(200);
    } finally {
      globalThis.fetch = original;
    }
  });

  it("reports the device as active on /claim/status", async () => {
    const env = envWith();
    const original = globalThis.fetch;
    globalThis.fetch = mockTrakteer({ 1: [supportRow()] });
    try {
      await worker.fetch(post("/verify-trakteer", { device_id: DEVICE }), env);
      const response = await worker.fetch(
        new Request(`https://axo.test/claim/status?device_id=${DEVICE}`),
        env,
      );
      const payload = (await response.json()) as { active: boolean; order_id: string };
      expect(payload.active).toBe(true);
      expect(payload.order_id).toBe("TRK-2026-0001");
    } finally {
      globalThis.fetch = original;
    }
  });
});

describe("beatapi", () => {
  it("falls back with 503 until the key and base url are set", async () => {
    const env = envWith();
    const response = await worker.fetch(new Request("https://axo.test/v1/models"), env);
    expect(response.status).toBe(503);
    expect(((await response.json()) as { code: string }).code).toBe("beatapi_not_configured");
  });

  it("requires a valid claim before proxying", async () => {
    const env = envWith({ BEATAPI_KEY: "k", BEATAPI_BASE_URL: "https://beat.example" });
    const response = await worker.fetch(new Request("https://axo.test/v1/models"), env);
    expect(response.status).toBe(401);
  });

  it("trims a pasted endpoint back to the api root", () => {
    expect(beatapiBase({ BEATAPI_BASE_URL: "https://api.beatapi.io/v1/usage" })).toBe("https://api.beatapi.io");
    expect(beatapiBase({ BEATAPI_BASE_URL: "https://api.beatapi.io/v1/" })).toBe("https://api.beatapi.io");
    expect(beatapiBase({ BEATAPI_BASE_URL: "https://api.beatapi.io" })).toBe("https://api.beatapi.io");
    expect(beatapiBase({})).toBeNull();
  });

  it("separates free models from paid ones", () => {
    const payload = {
      data: [{ id: "deepseek-v4.1-flash-free" }, { id: "glm-5.3-flash-free" }, { id: "gpt-4o-mini" }],
    };
    expect(isFreeModel("kimi-k3.2-flash-free")).toBe(true);
    expect(isFreeModel("gpt-4o-mini")).toBe(false);
    expect(freeModelIds(payload)).toEqual(["deepseek-v4.1-flash-free", "glm-5.3-flash-free"]);
    expect(paidModelIds(payload)).toEqual(["gpt-4o-mini"]);
  });

  it("lists only free models to the app", async () => {
    const env = envWith({ BEATAPI_KEY: "k", BEATAPI_BASE_URL: "https://api.beatapi.io/v1/usage" });
    const claim = await activeClaim();
    const original = globalThis.fetch;
    globalThis.fetch = (async (input: RequestInfo | URL) => {
      expect(String(input)).toBe("https://api.beatapi.io/v1/models");
      return new Response(
        JSON.stringify({ data: [{ id: "deepseek-v4.1-flash-free" }, { id: "gpt-4o-mini" }] }),
        { status: 200 },
      );
    }) as typeof fetch;
    try {
      const response = await worker.fetch(
        new Request("https://axo.test/v1/models", { headers: { "x-axo-claim": claim } }),
        env,
      );
      expect(response.status).toBe(200);
      const payload = (await response.json()) as { data: { id: string }[]; free_only: boolean };
      expect(payload.free_only).toBe(true);
      expect(payload.data.map((row) => row.id)).toEqual(["deepseek-v4.1-flash-free"]);
    } finally {
      globalThis.fetch = original;
    }
  });

  it("refuses a paid model without calling upstream", async () => {
    const env = envWith({ BEATAPI_KEY: "k", BEATAPI_BASE_URL: "https://api.beatapi.io" });
    const claim = await activeClaim();
    const original = globalThis.fetch;
    let called = 0;
    globalThis.fetch = (async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/v1/models")) {
        called += 1;
        return new Response(JSON.stringify({ data: [{ id: "glm-5.3-flash-free" }] }), { status: 200 });
      }
      called += 100;
      return new Response("{}", { status: 200 });
    }) as typeof fetch;
    try {
      const response = await worker.fetch(
        new Request("https://axo.test/v1/chat/completions", {
          method: "POST",
          headers: { "x-axo-claim": claim, "content-type": "application/json" },
          body: JSON.stringify({ model: "gpt-4o-mini", messages: [{ role: "user", content: "hi" }] }),
        }),
        env,
      );
      expect(response.status).toBe(403);
      const payload = (await response.json()) as { code: string; error: string };
      expect(payload.code).toBe("paid_model_blocked");
      expect(payload.error).toContain("glm-5.3-flash-free");
      expect(called).toBe(1);
    } finally {
      globalThis.fetch = original;
    }
  });

  it("forwards a free model with the worker key and no claim header", async () => {
    const env = envWith({ BEATAPI_KEY: "secret-key", BEATAPI_BASE_URL: "https://api.beatapi.io" });
    const claim = await activeClaim();
    const original = globalThis.fetch;
    let seen: { url: string; auth: string | null; claim: string | null; body: string } | null = null;
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const headers = new Headers(init?.headers);
      seen = {
        url: String(input),
        auth: headers.get("authorization"),
        claim: headers.get("x-axo-claim"),
        body: String(init?.body ?? ""),
      };
      return new Response(JSON.stringify({ choices: [{ message: { content: "ok" } }] }), { status: 200 });
    }) as typeof fetch;
    try {
      const response = await worker.fetch(
        new Request("https://axo.test/v1/chat/completions", {
          method: "POST",
          headers: { "x-axo-claim": claim, "content-type": "application/json" },
          body: JSON.stringify({ model: "deepseek-v4.1-flash-free", messages: [{ role: "user", content: "hi" }] }),
        }),
        env,
      );
      expect(response.status).toBe(200);
      expect(seen).not.toBeNull();
      const call = seen as unknown as { url: string; auth: string | null; claim: string | null; body: string };
      expect(call.url).toBe("https://api.beatapi.io/v1/chat/completions");
      expect(call.auth).toBe("Bearer secret-key");
      expect(call.claim).toBeNull();
      expect(JSON.parse(call.body).model).toBe("deepseek-v4.1-flash-free");
    } finally {
      globalThis.fetch = original;
    }
  });

  it("probes a working key and reports the model count", async () => {
    const probe = await probeKey("https://beat.example", "k", (async () =>
      new Response(JSON.stringify({ data: [{ id: "a" }, { id: "b" }] }), { status: 200 })) as typeof fetch);
    expect(probe.ok).toBe(true);
    expect(probe.models).toBe(2);
  });

  it("reports the reason a key is rejected", async () => {
    const probe = await probeKey("https://beat.example", "bad", (async () =>
      new Response("invalid api key", { status: 401 })) as typeof fetch);
    expect(probe.ok).toBe(false);
    expect(probe.status).toBe(401);
    expect(probe.error).toContain("invalid api key");
  });
});

type AuthPayload = {
  ok: boolean;
  session_token: string;
  account: { email: string; tier: string; devices: { active: number; max: number } };
  claim: { device_id: string; signature: string } | null;
  public_key: string | null;
  code?: string;
  replaced_device?: string | null;
};

async function registerUser(
  env: Env,
  overrides: Record<string, unknown> = {},
): Promise<AuthPayload> {
  const response = await worker.fetch(
    post("/auth/register", {
      name: "Rina",
      email: "rina@example.com",
      password: "rahasia123",
      device_id: DEVICE,
      ...overrides,
    }),
    env,
  );
  expect(response.status).toBe(200);
  return (await response.json()) as AuthPayload;
}

async function signIn(
  env: Env,
  body: Record<string, unknown>,
): Promise<{ status: number; payload: AuthPayload }> {
  const response = await worker.fetch(post("/auth/login", body), env);
  return { status: response.status, payload: (await response.json()) as AuthPayload };
}

describe("accounts", () => {
  it("registers an account, stores a hash, and opens a session", async () => {
    const env = envWith();
    const payload = await registerUser(env);
    expect(payload.session_token).toHaveLength(64);
    expect(payload.account.email).toBe("rina@example.com");
    expect(payload.account.tier).toBe("free");
    const stored = JSON.parse(
      (env.AXO_LICENSES as unknown as FakeKv).store.get("user:rina@example.com") ?? "{}",
    ) as { password: string };
    expect(stored.password.startsWith("pbkdf2$")).toBe(true);
    expect(stored.password).not.toContain("rahasia123");

    const me = await worker.fetch(
      new Request(`https://axo.test/auth/me?session_token=${payload.session_token}`),
      env,
    );
    expect(me.status).toBe(200);
    const summary = (await me.json()) as { account: { email: string } };
    expect(summary.account.email).toBe("rina@example.com");
  });

  it("refuses a duplicate email and a password under six characters", async () => {
    const env = envWith();
    await registerUser(env);
    const duplicate = await worker.fetch(
      post("/auth/register", {
        name: "Rina",
        email: "RINA@example.com",
        password: "rahasia123",
        device_id: "AXO-BBBB-2222",
      }),
      env,
    );
    expect(duplicate.status).toBe(409);
    expect(((await duplicate.json()) as { code: string }).code).toBe("EMAIL_TAKEN");

    const short = await worker.fetch(
      post("/auth/register", {
        name: "Tio",
        email: "tio@example.com",
        password: "12345",
        device_id: "AXO-BBBB-2222",
      }),
      env,
    );
    expect(short.status).toBe(400);
    expect(((await short.json()) as { code: string }).code).toBe("PASSWORD_SHORT");
  });

  it("rejects a wrong password", async () => {
    const env = envWith();
    await registerUser(env);
    const { status, payload } = await signIn(env, {
      email: "rina@example.com",
      password: "salah-sekali",
      device_id: DEVICE,
    });
    expect(status).toBe(401);
    expect(payload.code).toBe("INVALID_CREDENTIALS");
  });

  it("upgrades the account and signs a claim for this device", async () => {
    const env = envWith();
    const registered = await registerUser(env);
    const original = globalThis.fetch;
    globalThis.fetch = mockTrakteer({
      1: [supportRow({ supporter_email: "Rina@Example.com", supporter_message: "makasih" })],
    });
    try {
      const response = await worker.fetch(
        post("/verify-trakteer", {
          device_id: DEVICE,
          session_token: registered.session_token,
        }),
        env,
      );
      expect(response.status).toBe(200);
      const payload = (await response.json()) as AuthPayload & {
        account: { tier: string; expires_at: number; order_id: string };
      };
      expect(payload.account.tier).toBe("pro");
      expect(payload.account.order_id).toBe("TRK-2026-0001");
      expect(payload.claim?.device_id).toBe(DEVICE);
      expect(
        await verifyClaim(
          {
            ...payload.claim!,
            order_id: "TRK-2026-0001",
            expires_at: payload.account.expires_at,
            amount_idr: 40000,
            supporter_email: null,
            key_id: "axo-claim-1",
          } as never,
          payload.public_key!,
          Math.floor(Date.now() / 1000),
        ),
      ).toBe(true);
    } finally {
      globalThis.fetch = original;
    }
  });

  it("carries Pro to a second device and refuses a third", async () => {
    const env = envWith();
    const registered = await registerUser(env);
    const original = globalThis.fetch;
    globalThis.fetch = mockTrakteer({
      1: [supportRow({ supporter_email: "rina@example.com", supporter_message: "makasih" })],
    });
    let envAfter = env;
    try {
      await worker.fetch(
        post("/verify-trakteer", { device_id: DEVICE, session_token: registered.session_token }),
        envAfter,
      );
    } finally {
      globalThis.fetch = original;
    }
    envAfter = env;

    const second = await signIn(envAfter, {
      email: "rina@example.com",
      password: "rahasia123",
      device_id: "AXO-BBBB-2222",
    });
    expect(second.status).toBe(200);
    expect(second.payload.account.tier).toBe("pro");
    expect(second.payload.claim?.device_id).toBe("AXO-BBBB-2222");
    expect(second.payload.account.devices.active).toBe(2);

    const third = await signIn(envAfter, {
      email: "rina@example.com",
      password: "rahasia123",
      device_id: "AXO-CCCC-3333",
    });
    expect(third.status).toBe(409);
    expect(third.payload.code).toBe("DEVICE_LIMIT_REACHED");
    expect(third.payload.account).toBeUndefined();

    const replaced = await signIn(envAfter, {
      email: "rina@example.com",
      password: "rahasia123",
      device_id: "AXO-CCCC-3333",
      replace_oldest_device: true,
    });
    expect(replaced.status).toBe(200);
    expect(replaced.payload.replaced_device).toBe(DEVICE);
    expect(replaced.payload.account.devices.active).toBe(2);
  });

  it("slows a password guessing loop down", async () => {
    const env = envWith();
    await registerUser(env);
    let last = 0;
    for (let attempt = 0; attempt < 9; attempt += 1) {
      const { status } = await signIn(env, {
        email: "rina@example.com",
        password: `salah-${attempt}`,
        device_id: DEVICE,
      });
      last = status;
    }
    expect(last).toBe(429);
    const blocked = await signIn(env, {
      email: "rina@example.com",
      password: "rahasia123",
      device_id: DEVICE,
    });
    expect(blocked.status).toBe(429);
    expect(blocked.payload.code).toBe("TOO_MANY_ATTEMPTS");
  });

  it("grants Pro only with the admin token", async () => {
    const env = envWith({ AXO_ADMIN_TOKEN: "admin-secret" });
    await registerUser(env);
    const denied = await worker.fetch(
      post("/admin/grant-pro", { email: "rina@example.com" }),
      env,
    );
    expect(denied.status).toBe(401);
    const granted = await worker.fetch(
      post("/admin/grant-pro", { email: "rina@example.com", days: 30 }, { "x-axo-admin": "admin-secret" }),
      env,
    );
    expect(granted.status).toBe(200);
    const payload = (await granted.json()) as { account: { tier: string; expires_at: number } };
    expect(payload.account.tier).toBe("pro");
    expect(payload.account.expires_at).toBeGreaterThan(Math.floor(Date.now() / 1000));
  });

  it("frees a device slot on logout", async () => {
    const env = envWith();
    const registered = await registerUser(env);
    const second = await signIn(env, {
      email: "rina@example.com",
      password: "rahasia123",
      device_id: "AXO-BBBB-2222",
    });
    const out = await worker.fetch(
      post("/auth/logout", { session_token: second.payload.session_token }),
      env,
    );
    expect(out.status).toBe(200);
    const me = await worker.fetch(
      new Request(`https://axo.test/auth/me?session_token=${second.payload.session_token}`),
      env,
    );
    expect(me.status).toBe(401);
    const again = await signIn(env, {
      email: "rina@example.com",
      password: "rahasia123",
      device_id: "AXO-BBBB-2222",
    });
    expect(again.status).toBe(200);
    expect(registered.account.devices.active).toBe(1);
  });
});
