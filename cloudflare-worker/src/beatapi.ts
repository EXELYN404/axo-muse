//! BeatAPI Pro probe and proxy.
//!
//! The key is a Worker secret. Nothing here logs it: a probe returns only the
//! status code, the model count, and a short reason when the key is rejected.

export type Probe = {
  ok: boolean;
  status: number;
  models: number;
  base_url: string;
  error?: string;
};

/**
 * The proxy appends `/v1/...` itself, so a pasted endpoint such as
 * `https://api.beatapi.io/v1/usage` is trimmed back to its root.
 */
export function beatapiBase(env: { BEATAPI_BASE_URL?: string }): string | null {
  const raw = env.BEATAPI_BASE_URL?.trim();
  if (!raw) return null;
  return raw
    .replace(/\/+$/, "")
    .replace(/\/v1\/usage$/i, "")
    .replace(/\/v1$/i, "")
    .replace(/\/+$/, "");
}

export function beatapiConfigured(env: {
  BEATAPI_KEY?: string;
  BEATAPI_BASE_URL?: string;
}): boolean {
  return Boolean(env.BEATAPI_KEY?.trim() && beatapiBase(env));
}

export async function probeKey(
  baseUrl: string,
  key: string,
  fetchImpl: typeof fetch = fetch,
): Promise<Probe> {
  const base = baseUrl.replace(/\/+$/, "");
  const attempt = async (path: string): Promise<Probe> => {
    try {
      const response = await fetchImpl(`${base}${path}`, {
        headers: { authorization: `Bearer ${key}`, accept: "application/json" },
      });
      const text = await response.text();
      let models = 0;
      try {
        const payload = JSON.parse(text) as { data?: unknown[] };
        models = Array.isArray(payload.data) ? payload.data.length : 0;
      } catch {
        models = 0;
      }
      if (response.ok) return { ok: true, status: response.status, models, base_url: base };
      return {
        ok: false,
        status: response.status,
        models,
        base_url: base,
        error: text.slice(0, 200) || `BeatAPI answered ${response.status}`,
      };
    } catch (error) {
      return {
        ok: false,
        status: 0,
        models: 0,
        base_url: base,
        error: error instanceof Error ? error.message : String(error),
      };
    }
  };
  const models = await attempt("/models");
  if (models.ok || models.status !== 404) return models;
  return attempt("/v1/models");
}

/// Free models carry a `-free` suffix upstream. The token is scoped to them, but
/// a future top-up would unlock paid ids, so the Worker refuses anything else.
export const FREE_SUFFIX = /-free$/i;

export function isFreeModel(id: unknown): boolean {
  return typeof id === "string" && FREE_SUFFIX.test(id.trim());
}

export function freeModelIds(payload: unknown): string[] {
  const data = (payload as { data?: unknown } | null)?.data;
  if (!Array.isArray(data)) return [];
  return data
    .map((row) => (row as { id?: unknown })?.id)
    .filter(isFreeModel)
    .map((id) => String(id).trim());
}

export function paidModelIds(payload: unknown): string[] {
  const data = (payload as { data?: unknown } | null)?.data;
  if (!Array.isArray(data)) return [];
  return data
    .map((row) => (row as { id?: unknown })?.id)
    .filter((id) => typeof id === "string" && id.trim() && !isFreeModel(id))
    .map((id) => String(id).trim());
}
