import { afterEach, describe, expect, it } from "vitest";
import { api, AxoApiError } from "../src/lib/api";

const original = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = original;
});

describe("api client", () => {
  it("explains an unreachable engine instead of leaking a bare status", async () => {
    globalThis.fetch = (async () => new Response("", { status: 502 })) as typeof fetch;
    await expect(api.projects()).rejects.toThrow(/unreachable/);
  });

  it("reports a connection failure with status 0", async () => {
    globalThis.fetch = (async () => {
      throw new TypeError("Failed to fetch");
    }) as typeof fetch;
    await expect(api.health()).rejects.toMatchObject({ status: 0 });
  });

  it("surfaces a server-provided detail", async () => {
    globalThis.fetch = (async () =>
      new Response("no such project", { status: 400 })) as typeof fetch;
    const error = await api.projects().catch((caught) => caught);
    expect(error).toBeInstanceOf(AxoApiError);
    expect(error.message).toBe("no such project");
  });
});
