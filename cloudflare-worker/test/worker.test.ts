import { describe, expect, it } from "vitest";
import worker, { type Env } from "../src/index";
import { publicKeyHex, signClaim, verifyClaim } from "../src/claims";
import { findSupport, parseSupports, pageDecision } from "../src/trakteer";
import { probeKey } from "../src/beatapi";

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
