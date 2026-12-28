use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use serde_json::{Value, json};

use super::*;
use crate::{
    Device, ExpirationStrategy,
    test_license_file::{encrypt_contents, sign_license_file},
    test_server::{TEST_KEY_ID, encoded_public_key, test_key},
};

const LICENSE_KEY: &str = "ATLAS-7AB34-BAMJ7-SB9H4-QXJTT";
const FINGERPRINT: &str = "test-fingerprint";

fn contents() -> Value {
    json!({
        "meta": {
            "issued": "2027-01-15T08:00:00Z",
            "expiry": "2027-02-14T08:00:00Z",
            "ttl": 2_592_000,
            "scope": null,
        },
        "license": {
            "id": "lic0000000000001",
            "name": null,
            "key_hash": sha256_hex(LICENSE_KEY),
            "expires_at": null,
            "activated_at": null,
            "status": "active",
            "expired": false,
            "trial": false,
        },
        "limits": { "max_devices": null, "max_seats": null, "max_processes": null },
        "entitlements": [{ "code": "PRO", "name": "Pro" }],
        "heartbeat": { "required": false, "interval_seconds": null, "grace_seconds": null },
        "expiration": { "strategy": "expire", "grace_period_seconds": null },
    })
}

fn device_contents() -> Value {
    let mut contents = contents();
    contents["meta"]["scope"] = json!({ "fingerprint_hash": sha256_hex(FINGERPRINT) });
    contents
}

fn signed_file(encoded: &str, algorithm: LicenseFileAlgorithm) -> OpenLicenseFileRequest {
    let key = test_key(1);
    let license_file = sign_license_file(encoded, algorithm, &key, TEST_KEY_ID);

    OpenLicenseFileRequest::new(license_file, LICENSE_KEY, algorithm)
        .signing_key(TEST_KEY_ID, encoded_public_key(&key))
        .device(Device::new(FINGERPRINT))
}

fn plain_file(contents: &Value) -> OpenLicenseFileRequest {
    signed_file(
        &STANDARD.encode(contents.to_string()),
        LicenseFileAlgorithm::Plain,
    )
}

fn encrypted_file(contents: &Value, key_material: &str) -> OpenLicenseFileRequest {
    signed_file(
        &encrypt_contents(contents, key_material),
        LicenseFileAlgorithm::Encrypted,
    )
}

#[track_caller]
fn assert_invalid(request: OpenLicenseFileRequest, case: &str) {
    let result = open_license_file(request);
    assert!(
        matches!(result, Err(Error::InvalidLicenseFile)),
        "{case}: {result:?}"
    );
}

#[test]
fn an_error_of_the_device_reaches_the_caller() {
    let device_key = format!("{LICENSE_KEY}{}", sha256_hex(FINGERPRINT));
    for request in [
        plain_file(&device_contents()),
        encrypted_file(&device_contents(), &device_key),
    ] {
        let result = open_license_file(
            request.device(|| Err(Error::fingerprint_unavailable("the function failed"))),
        );

        assert!(
            matches!(&result, Err(Error::FingerprintUnavailable(cause)) if cause.to_string() == "the function failed"),
            "{result:?}"
        );
    }
}

#[test]
fn the_device_is_read_only_for_a_file_for_one_device_and_only_once() {
    let device_key = format!("{LICENSE_KEY}{}", sha256_hex(FINGERPRINT));
    for (request, expected) in [
        (plain_file(&contents()), 0),
        (encrypted_file(&contents(), LICENSE_KEY), 0),
        (plain_file(&device_contents()), 1),
        (encrypted_file(&device_contents(), &device_key), 1),
    ] {
        let reads = Arc::new(AtomicUsize::new(0));
        let counter = reads.clone();
        open_license_file(request.device(move || {
            counter.fetch_add(1, Ordering::Relaxed);
            Ok(Device::new(FINGERPRINT))
        }))
        .unwrap();

        assert_eq!(reads.load(Ordering::Relaxed), expected);
    }
}

#[test]
fn a_text_that_is_not_a_license_file_is_refused() {
    let not_json = STANDARD.encode("not JSON");
    let no_fields = STANDARD.encode("{}");
    for text in ["", "\n", "-----", "not Base64", "é", &not_json, &no_fields] {
        for algorithm in [LicenseFileAlgorithm::Encrypted, LicenseFileAlgorithm::Plain] {
            let request = OpenLicenseFileRequest::new(text, LICENSE_KEY, algorithm)
                .signing_key(TEST_KEY_ID, encoded_public_key(&test_key(1)));
            assert_invalid(request, text);
        }
    }
}

#[test]
fn a_signed_file_with_a_damaged_ciphertext_is_refused() {
    let part = |length| STANDARD.encode(vec![0; length]);
    let (content, nonce, tag) = (part(32), part(12), part(16));

    for encoded in [
        String::new(),
        "..".to_owned(),
        format!("{content}.{nonce}"),
        format!("{content}.{nonce}.{tag}.{tag}"),
        format!("{content}.*.{tag}"),
        format!("{content}..{tag}"),
        format!("{content}.{}.{tag}", part(8)),
        format!("{content}.{}.{tag}", part(16)),
        format!("{content}.{nonce}.{}", part(4)),
        format!(".{nonce}."),
        format!("{content}.{nonce}.{tag}"),
    ] {
        assert_invalid(
            signed_file(&encoded, LicenseFileAlgorithm::Encrypted),
            &encoded,
        );
    }
}

#[test]
fn a_signed_file_without_a_required_field_is_refused() {
    open_license_file(plain_file(&contents())).unwrap();

    for pointer in [
        "/meta",
        "/meta/issued",
        "/meta/expiry",
        "/meta/ttl",
        "/license",
        "/license/id",
        "/license/key_hash",
        "/license/status",
        "/license/expired",
        "/limits",
        "/entitlements",
        "/entitlements/0/code",
        "/heartbeat",
        "/heartbeat/required",
        "/expiration",
        "/expiration/strategy",
    ] {
        let mut contents = contents();
        let (parent, field) = pointer.rsplit_once('/').unwrap();
        contents
            .pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(field)
            .unwrap();
        assert_invalid(plain_file(&contents), pointer);
    }

    let mut with_empty_scope = contents();
    with_empty_scope["meta"]["scope"] = json!({});
    assert_invalid(plain_file(&with_empty_scope), "an empty scope");

    let mut without_tracked = contents();
    without_tracked["process_heartbeat"] = json!({});
    assert_invalid(plain_file(&without_tracked), "empty process settings");
}

#[test]
fn a_new_rule_and_a_very_long_grace_period_are_kept() {
    let mut contents = contents();
    contents["expiration"] = json!({ "strategy": "a_new_rule", "grace_period_seconds": u64::MAX });
    let expiration = open_license_file(plain_file(&contents)).unwrap().expiration;

    assert_eq!(
        expiration.strategy,
        ExpirationStrategy::Unknown("a_new_rule".into())
    );
    assert_eq!(expiration.grace_period.unwrap().as_secs(), u64::MAX);
}
