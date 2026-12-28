//! Trakteer support lookup.
//!
//! Trakteer caps `limit` at 25, so a single request only ever sees the newest
//! page. A buyer whose support is a few days old would never be found, which is
//! why the lookup walks the newest `MAX_PAGES` pages before giving up.

export type Support = {
  id: string;
  order_id: string | null;
  email: string | null;
  message: string | null;
  quantity: number | null;
  unit_price: number | null;
  total: number | null;
  status: string | null;
};

export const ENDPOINT = "https://api.trakteer.id/v1/public/supports";

export function normalize(value: string): string {
  return [...value].filter((char) => /[0-9a-z]/i.test(char)).join("").toUpperCase();
}

/**
 * The live API answers `{status, result: {data: [...], meta: {pagination}}}`, while
 * fixtures and older shapes use `supports` or a bare array, so accept all of them.
 */
export function supportsOf(payload: unknown): unknown[] {
  if (Array.isArray(payload)) return payload;
  const body = payload as { result?: unknown; supports?: unknown; data?: unknown } | null;
  const result = body?.result as { supports?: unknown; data?: unknown } | undefined;
  const candidates = [result?.supports, result?.data, body?.supports, body?.data];
  const rows = candidates.find((value) => Array.isArray(value));
  return (rows as unknown[] | undefined) ?? [];
}

export function parseSupports(payload: unknown): Support[] {
  const rows = supportsOf(payload);
  return rows.map((row) => {
    const item = row as Record<string, unknown>;
    const pick = (...keys: string[]): unknown => {
      for (const key of keys) {
        const value = item[key];
        if (value !== undefined && value !== null && value !== "") return value;
      }
      return null;
    };
    const number = (value: unknown): number | null => {
      const parsed = Number(value);
      return Number.isFinite(parsed) ? parsed : null;
    };
    const text = (value: unknown): string | null =>
      typeof value === "string" ? value : value === null ? null : String(value);
    return {
      id: text(pick("id")) ?? "",
      order_id: text(pick("order_id", "orderId")),
      email: text(pick("supporter_email", "email")),
      message: text(pick("supporter_message", "message")),
      quantity: number(pick("quantity")),
      unit_price: number(pick("price", "unit_price", "unitPrice")),
      total: number(pick("total", "amount")),
      status: text(pick("status")),
    };
  });
}

export function amountIdr(support: Support): number {
  if (support.total && support.total > 0) return support.total;
  if (support.quantity && support.unit_price) return support.quantity * support.unit_price;
  return support.unit_price ?? 0;
}

export function isSettled(support: Support): boolean {
  if (!support.status) return true;
  return ![
    "pending",
    "unpaid",
    "failed",
    "cancel",
    "cancelled",
    "canceled",
    "expired",
    "refund",
    "refunded",
  ].includes(support.status.toLowerCase());
}

export function bindsDevice(support: Support, deviceId: string): boolean {
  const wanted = normalize(deviceId);
  if (!wanted) return false;
  return normalize(support.message ?? "").includes(wanted);
}

export function matchesQuery(support: Support, query: string): boolean {
  const needle = query.trim().toLowerCase();
  if (!needle) return false;
  return [support.order_id, support.email, support.message].some(
    (value) => value !== null && value.toLowerCase().includes(needle),
  );
}

export type PageStep = { found: Support } | { stop: true } | { next: true };

export function pageDecision(rows: Support[], query: string, pageSize: number): PageStep {
  const found = rows.find((row) => matchesQuery(row, query));
  if (found) return { found };
  if (rows.length < pageSize) return { stop: true };
  return { next: true };
}

export async function fetchPage(
  apiKey: string,
  page: number,
  pageSize: number,
  fetchImpl: typeof fetch = fetch,
): Promise<Support[]> {
  const url = new URL(ENDPOINT);
  url.searchParams.set("limit", String(pageSize));
  url.searchParams.set("page", String(Math.max(1, page)));
  const response = await fetchImpl(url.toString(), {
    headers: { key: apiKey, accept: "application/json" },
  });
  const payload = await response.json().catch(() => null);
  if (!response.ok) {
    const message =
      (payload as { message?: string } | null)?.message ?? `Trakteer answered ${response.status}`;
    throw new Error(message);
  }
  return parseSupports(payload);
}

export async function findSupport(
  apiKey: string,
  query: string,
  options: { maxPages: number; pageSize: number; fetchImpl?: typeof fetch },
): Promise<Support | null> {
  for (let page = 1; page <= options.maxPages; page += 1) {
    const rows = await fetchPage(apiKey, page, options.pageSize, options.fetchImpl);
    const step = pageDecision(rows, query, options.pageSize);
    if ("found" in step) return step.found;
    if ("stop" in step) return null;
  }
  return null;
}
