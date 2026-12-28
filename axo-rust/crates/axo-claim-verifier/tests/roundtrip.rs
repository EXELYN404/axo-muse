//! The verifier signs, the client verifies: the two halves of Axo Pass.

use axo_billing::trakteer::Support;
use axo_billing::{verify_claim, Billing, ClaimError, PASS_UNIT_IDR, PRICE_IDR, TIER_PRO};
use axo_claim_verifier::{issue, Bindings, IssueError, Issuer};

const DEVICE: &str = "AXO-8F92-31A4";
const OTHER: &str = "AXO-1111-2222";

fn issuer() -> Issuer {
    Issuer::from_seed_hex(&"11".repeat(32)).unwrap()
}

fn support(order: &str, device: &str, total: i64) -> Support {
    Support {
        id: order.into(),
        order_id: Some(order.into()),
        email: Some("buyer@mail.com".into()),
        message: Some(format!("Axo Pass {device}")),
        quantity: Some(8),
        unit_price: Some(PASS_UNIT_IDR),
        total: Some(total),
        status: Some("success".into()),
        created_at: None,
    }
}

#[test]
fn a_signed_claim_verifies_and_activates() {
    let issuer = issuer();
    let bindings = Bindings::in_memory().unwrap();
    let now = axo_billing::now();
    let claim = issue(
        &bindings,
        &issuer,
        &support("TRK-1", DEVICE, PRICE_IDR),
        DEVICE,
        "TRK-1",
        now,
    )
    .unwrap();

    verify_claim(&claim, &issuer.verifying_key(), DEVICE, now).unwrap();

    let billing = Billing::in_memory_with_key(issuer.verifying_key()).unwrap();
    // The client's own device id differs from the fixture, so this claim is
    // refused — proving the device check, not just the signature.
    assert!(matches!(
        billing.apply_claim(&claim).unwrap_err(),
        ClaimError::InvalidClaim(_)
    ));
}

#[test]
fn the_same_order_cannot_bind_a_second_device() {
    let issuer = issuer();
    let bindings = Bindings::in_memory().unwrap();
    let now = axo_billing::now();
    issue(
        &bindings,
        &issuer,
        &support("TRK-1", DEVICE, PRICE_IDR),
        DEVICE,
        "TRK-1",
        now,
    )
    .unwrap();
    // The same order id, but this buyer pasted a second device's id.
    let second = issue(
        &bindings,
        &issuer,
        &support("TRK-1", OTHER, PRICE_IDR),
        OTHER,
        "TRK-1",
        now,
    );
    assert!(matches!(second.unwrap_err(), IssueError::AlreadyBoundToAnotherDevice));
}

#[test]
fn a_renewal_extends_the_existing_pass() {
    let issuer = issuer();
    let bindings = Bindings::in_memory().unwrap();
    let now = axo_billing::now();
    let first = issue(
        &bindings,
        &issuer,
        &support("TRK-1", DEVICE, PRICE_IDR),
        DEVICE,
        "TRK-1",
        now,
    )
    .unwrap();
    let second = issue(
        &bindings,
        &issuer,
        &support("TRK-2", DEVICE, PRICE_IDR),
        DEVICE,
        "TRK-2",
        now,
    )
    .unwrap();
    assert_eq!(second.expires_at - first.expires_at, 30 * 86_400);
}

#[test]
fn an_unsettled_support_is_refused() {
    let issuer = issuer();
    let bindings = Bindings::in_memory().unwrap();
    let mut unpaid = support("TRK-1", DEVICE, PRICE_IDR);
    unpaid.status = Some("pending".into());
    assert!(matches!(
        issue(&bindings, &issuer, &unpaid, DEVICE, "TRK-1", axo_billing::now()).unwrap_err(),
        IssueError::NotSettled { .. }
    ));
}

#[test]
fn an_underpaid_support_is_refused() {
    let issuer = issuer();
    let bindings = Bindings::in_memory().unwrap();
    assert!(matches!(
        issue(
            &bindings,
            &issuer,
            &support("TRK-1", DEVICE, 5_000),
            DEVICE,
            "TRK-1",
            axo_billing::now()
        )
        .unwrap_err(),
        IssueError::AmountTooLow { paid_idr: 5_000 }
    ));
}

#[test]
fn a_support_without_the_device_id_is_refused() {
    let issuer = issuer();
    let bindings = Bindings::in_memory().unwrap();
    assert!(matches!(
        issue(
            &bindings,
            &issuer,
            &support("TRK-1", OTHER, PRICE_IDR),
            DEVICE,
            "TRK-1",
            axo_billing::now()
        )
        .unwrap_err(),
        IssueError::DeviceNotBound
    ));
}

#[test]
fn a_malformed_device_id_is_refused() {
    let issuer = issuer();
    let bindings = Bindings::in_memory().unwrap();
    assert!(matches!(
        issue(
            &bindings,
            &issuer,
            &support("TRK-1", "AXO-1", PRICE_IDR),
            "AXO-1",
            "TRK-1",
            axo_billing::now()
        )
        .unwrap_err(),
        IssueError::InvalidDeviceId
    ));
}

#[test]
fn a_claim_does_not_verify_for_another_device() {
    let issuer = issuer();
    let bindings = Bindings::in_memory().unwrap();
    let now = axo_billing::now();
    let claim = issue(
        &bindings,
        &issuer,
        &support("TRK-1", DEVICE, PRICE_IDR),
        DEVICE,
        "TRK-1",
        now,
    )
    .unwrap();
    assert!(verify_claim(&claim, &issuer.verifying_key(), OTHER, now).is_err());
    assert!(verify_claim(&claim, &issuer.verifying_key(), DEVICE, claim.expires_at).is_err());
}

#[test]
fn a_second_issuer_key_cannot_impersonate_the_first() {
    let issuer = issuer();
    let rogue = Issuer::from_seed_hex(&"22".repeat(32)).unwrap();
    let bindings = Bindings::in_memory().unwrap();
    let now = axo_billing::now();
    let claim = issue(
        &bindings,
        &rogue,
        &support("TRK-1", DEVICE, PRICE_IDR),
        DEVICE,
        "TRK-1",
        now,
    )
    .unwrap();
    assert!(verify_claim(&claim, &issuer.verifying_key(), DEVICE, now).is_err());
}

#[test]
fn the_client_reaches_pro_with_a_genuine_claim() {
    let issuer = issuer();
    let bindings = Bindings::in_memory().unwrap();
    let billing = Billing::in_memory_with_key(issuer.verifying_key()).unwrap();
    let device = billing.device_id();
    let now = axo_billing::now();
    let claim = issue(
        &bindings,
        &issuer,
        &support("TRK-9", &device, PRICE_IDR),
        &device,
        "TRK-9",
        now,
    )
    .unwrap();
    let outcome = billing.apply_claim(&claim).unwrap();
    assert_eq!(outcome.status.tier, TIER_PRO);
    assert_eq!(outcome.status.days_remaining, 30);
}
