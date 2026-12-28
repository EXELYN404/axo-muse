//! Ed25519 claims, byte-compatible with `axo-billing::claim_payload`.
//!
//! The payload is `device_id|order_id|expires_at`; the client verifies the
//! signature with the public half pinned at build time, so this module is the
//! only place that ever touches the seed.

import * as ed from "@noble/ed25519";

export type Claim = {
  device_id: string;
  order_id: string;
  expires_at: number;
  amount_idr: number;
  supporter_email: string | null;
  signature: string;
  key_id: string;
};

export function toHex(bytes: Uint8Array): string {
  return [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

export function fromHex(value: string): Uint8Array {
  const clean = value.trim().replace(/^0x/, "");
  if (clean.length % 2 !== 0) throw new Error("hex string has an odd length");
  const bytes = new Uint8Array(clean.length / 2);
  for (let index = 0; index < bytes.length; index += 1) {
    const pair = clean.slice(index * 2, index * 2 + 2);
    const byte = Number.parseInt(pair, 16);
    if (Number.isNaN(byte)) throw new Error(`${pair} is not hex`);
    bytes[index] = byte;
  }
  return bytes;
}

export function seedFrom(env: { AXO_CLAIM_SEED?: string }): Uint8Array | null {
  const raw = env.AXO_CLAIM_SEED?.trim();
  if (!raw) return null;
  const seed = fromHex(raw);
  if (seed.length !== 32) throw new Error("AXO_CLAIM_SEED must be 32 bytes of hex");
  return seed;
}

export async function publicKeyHex(seed: Uint8Array): Promise<string> {
  return toHex(await ed.getPublicKeyAsync(seed));
}

export function claimPayload(deviceId: string, orderId: string, expiresAt: number): string {
  return `${deviceId}|${orderId}|${expiresAt}`;
}

export async function signClaim(
  seed: Uint8Array,
  fields: Omit<Claim, "signature">,
): Promise<Claim> {
  const message = new TextEncoder().encode(
    claimPayload(fields.device_id, fields.order_id, fields.expires_at),
  );
  const signature = await ed.signAsync(message, seed);
  return { ...fields, signature: toHex(signature) };
}

export async function verifyClaim(claim: Claim, publicKey: string, now: number): Promise<boolean> {
  if (!claim.device_id || !claim.order_id) return false;
  if (claim.expires_at <= now) return false;
  const message = new TextEncoder().encode(
    claimPayload(claim.device_id, claim.order_id, claim.expires_at),
  );
  try {
    return await ed.verifyAsync(fromHex(claim.signature), message, fromHex(publicKey));
  } catch {
    return false;
  }
}
