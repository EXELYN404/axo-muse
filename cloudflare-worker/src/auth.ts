//! Axo accounts: registration, sign-in, and the two-device ceiling.
//!
//! Passwords never leave the Worker in clear text and are stored as
//! PBKDF2-SHA256 with a per-account salt. Sessions are random 32-byte tokens in
//! KV, so a leaked database dump still holds no usable credential.
//!
//! A Pro account may sign in on two devices at once. The third device is
//! refused with `DEVICE_LIMIT_REACHED` unless the caller explicitly asks to
//! replace the oldest one, which is how a lost phone is recovered.

import { normalize } from "./trakteer";

export const MAX_DEVICES = 2;
// The Workers runtime rejects PBKDF2 above 100k iterations, so that is the
// ceiling. The count is stored with each hash, so raising it later stays
// compatible with accounts created now.
const PBKDF2_ITERATIONS = 100_000;
export const SESSION_TTL_SECONDS = 60 * 86_400;

export type Device = {
  device_id: string;
  label: string | null;
  first_seen: number;
  last_seen: number;
};

export type Account = {
  id: string;
  name: string;
  email: string;
  password: string;
  created_at: number;
  tier: "free" | "pro";
  expires_at: number | null;
  order_id: string | null;
  amount_idr: number;
  devices: Device[];
};

export type Session = {
  email: string;
  device_id: string;
  created_at: number;
};

export type PublicAccount = {
  name: string;
  email: string;
  created_at: number;
  tier: "free" | "pro";
  expires_at: number | null;
  order_id: string | null;
  devices: { active: number; max: number; list: Array<{ device_id: string; last_seen: number }> };
};

export function normalizeEmail(value: string): string {
  return value.trim().toLowerCase();
}

export function validEmail(value: string): boolean {
  return /^[^\s@]+@[^\s@]+\.[^\s@]{2,}$/.test(value.trim()) && value.trim().length <= 190;
}

export function accountKey(email: string): string {
  return `user:${normalizeEmail(email)}`;
}

export function sessionKey(token: string): string {
  return `session:${token}`;
}

export function toBase64(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary);
}

export function fromBase64(value: string): Uint8Array {
  const binary = atob(value);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index);
  return bytes;
}

export function randomToken(bytes = 32): string {
  const raw = new Uint8Array(bytes);
  crypto.getRandomValues(raw);
  return [...raw].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

async function derive(password: string, salt: Uint8Array, iterations: number): Promise<Uint8Array> {
  const key = await crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(password),
    "PBKDF2",
    false,
    ["deriveBits"],
  );
  const bits = await crypto.subtle.deriveBits(
    { name: "PBKDF2", salt: salt as unknown as BufferSource, iterations, hash: "SHA-256" },
    key,
    256,
  );
  return new Uint8Array(bits);
}

export async function hashPassword(password: string): Promise<string> {
  const salt = new Uint8Array(16);
  crypto.getRandomValues(salt);
  const hash = await derive(password, salt, PBKDF2_ITERATIONS);
  return `pbkdf2$${PBKDF2_ITERATIONS}$${toBase64(salt)}$${toBase64(hash)}`;
}

/** Compares in constant time so a timing signal cannot narrow the password. */
export async function verifyPassword(password: string, stored: string): Promise<boolean> {
  const parts = stored.split("$");
  if (parts.length !== 4 || parts[0] !== "pbkdf2") return false;
  const iterations = Number(parts[1]);
  if (!Number.isFinite(iterations) || iterations <= 0) return false;
  const salt = fromBase64(parts[2] ?? "");
  const expected = fromBase64(parts[3] ?? "");
  const actual = await derive(password, salt, iterations);
  if (actual.length !== expected.length) return false;
  let diff = 0;
  for (let index = 0; index < actual.length; index += 1) diff |= actual[index]! ^ expected[index]!;
  return diff === 0;
}

export function effectiveTier(account: Account, now: number): "free" | "pro" {
  return account.tier === "pro" && (account.expires_at ?? 0) > now ? "pro" : "free";
}

export function publicAccount(account: Account, now: number): PublicAccount {
  const devices = [...account.devices].sort((left, right) => right.last_seen - left.last_seen);
  return {
    name: account.name,
    email: account.email,
    created_at: account.created_at,
    tier: effectiveTier(account, now),
    expires_at: account.expires_at,
    order_id: account.order_id,
    devices: {
      active: devices.length,
      max: MAX_DEVICES,
      list: devices.map((device) => ({ device_id: device.device_id, last_seen: device.last_seen })),
    },
  };
}

export type DeviceOutcome =
  | { ok: true; replaced: string | null }
  | { ok: false; devices: Device[] };

/**
 * Records a sign-in. Only Pro accounts are held to the ceiling: a free account
 * is not paying for slots, and blocking it would lock someone out of their own
 * chat for no benefit.
 */
export function admitDevice(
  account: Account,
  deviceId: string,
  now: number,
  replaceOldest: boolean,
  label: string | null,
): DeviceOutcome {
  const pro = effectiveTier(account, now) === "pro";
  const existing = account.devices.find((device) => device.device_id === deviceId);
  if (existing) {
    existing.last_seen = now;
    if (label) existing.label = label;
    return { ok: true, replaced: null };
  }
  if (pro && account.devices.length >= MAX_DEVICES) {
    if (!replaceOldest) {
      return {
        ok: false,
        devices: [...account.devices].sort((left, right) => left.last_seen - right.last_seen),
      };
    }
    const oldest = [...account.devices].sort((left, right) => left.last_seen - right.last_seen)[0]!;
    account.devices = account.devices.filter((device) => device.device_id !== oldest.device_id);
    account.devices.push({ device_id: deviceId, label, first_seen: now, last_seen: now });
    return { ok: true, replaced: oldest.device_id };
  }
  account.devices.push({ device_id: deviceId, label, first_seen: now, last_seen: now });
  return { ok: true, replaced: null };
}

export function deviceValid(value: string): boolean {
  return normalize(value).length >= 6;
}

export function newAccountId(): string {
  return `usr_${randomToken(8)}`;
}
