//! The Cloudflare Worker signs claims with `@noble/ed25519`; this test proves
//! that signature verifies here, so a Worker deployment needs no Rust code
//! change to activate a client.

use axo_billing::{parse_public_key, verify_claim, Claim};

/// Public half of the fixture seed `9d61b19d...7f60` used by the Worker tests.
const WORKER_PUBLIC_KEY: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
/// `device_id|order_id|expires_at` = `AXO-7F3C-21B9|TRK-2026-0001|1800000000`.
const WORKER_SIGNATURE: &str = "2fe54bdfc482dd34b43a561585bbf1951bd79ca9cb9b43e002bb00e05bee091ab3940bca3440bbb951b8af72f57da190e01d0f2019af2f310fe506477e8fbb0d";

fn worker_claim() -> Claim {
    Claim {
        device_id: "AXO-7F3C-21B9".to_string(),
        order_id: "TRK-2026-0001".to_string(),
        expires_at: 1_800_000_000,
        amount_idr: 40_000,
        supporter_email: Some("buyer@example.com".to_string()),
        signature: WORKER_SIGNATURE.to_string(),
        key_id: "axo-claim-1".to_string(),
    }
}

#[test]
fn accepts_a_claim_signed_by_the_cloudflare_worker() {
    let key = parse_public_key(WORKER_PUBLIC_KEY).expect("worker public key parses");
    verify_claim(&worker_claim(), &key, "AXO-7F3C-21B9", 1_799_000_000)
        .expect("the worker signature verifies");
}

#[test]
fn refuses_the_worker_claim_on_another_device() {
    let key = parse_public_key(WORKER_PUBLIC_KEY).expect("worker public key parses");
    assert!(verify_claim(&worker_claim(), &key, "AXO-OTHER-1", 1_799_000_000).is_err());
}

#[test]
fn refuses_the_worker_claim_once_expired() {
    let key = parse_public_key(WORKER_PUBLIC_KEY).expect("worker public key parses");
    assert!(verify_claim(&worker_claim(), &key, "AXO-7F3C-21B9", 1_800_000_001).is_err());
}
