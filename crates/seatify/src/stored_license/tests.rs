use std::sync::Mutex;

use serde_json::json;
use time::{Duration, macros::datetime};

use super::*;

#[derive(Default)]
struct OneValue(Mutex<Option<Vec<u8>>>);

impl LicenseStore for OneValue {
    fn load(&self) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn save(&self, value: &[u8]) -> Result<(), StoreError> {
        *self.0.lock().unwrap() = Some(value.to_vec());
        Ok(())
    }

    fn delete(&self) -> Result<(), StoreError> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

fn store_with(value: &str) -> StoredLicenses {
    StoredLicenses(Arc::new(OneValue(Mutex::new(Some(value.into())))))
}

fn stored_json(store: &StoredLicenses) -> Value {
    serde_json::from_slice(&store.0.load().unwrap().unwrap()).unwrap()
}

fn full_license() -> StoredLicense {
    let user = LicenseUser::new("user-42")
        .email("anna@example.com")
        .first_name("Anna")
        .last_name("Berg");
    let mut license = StoredLicense::new(
        "ABCDE-FGHIJ-KLMNO-PQRST-UVWXY".to_owned(),
        Some(user),
        datetime!(2027-01-15 08:00:00.25 UTC),
    );
    license.license_file = Some("FILE".to_owned());
    license.heartbeat_seconds = Some(3600);
    license.process_heartbeat_seconds = Some(300);
    license.trial = true;
    license.refusal = Some(StoredRefusal {
        reason: LicenseReason::from("new_reason".to_owned()),
        license: Some(RefusedLicense {
            id: "lic00000000000001".to_owned(),
            name: Some("ATLAS Perpetual Desktop #0016".to_owned()),
            status: LicenseStatus::Expired,
            expired: true,
            expires_at: Some(datetime!(2027-01-14 08:00 UTC)),
            entitlements: vec![Entitlement {
                code: "API_ACCESS".to_owned(),
                name: "API Access".to_owned(),
            }],
            limits: Limits {
                max_devices: Some(6),
                max_seats: None,
                max_processes: None,
            },
            verified_at: datetime!(2027-01-15 08:00 UTC),
        }),
    });
    license
}

// The Go SDK and the Node.js SDK read and write these names.
#[tokio::test]
async fn the_file_has_the_format_of_the_other_sdks() {
    let store = store_with("");
    store.save(&full_license()).await.unwrap();

    assert_eq!(
        stored_json(&store),
        json!({
            "version": 1,
            "license_key": "ABCDE-FGHIJ-KLMNO-PQRST-UVWXY",
            "user": {
                "external_ref": "user-42",
                "email": "anna@example.com",
                "first_name": "Anna",
                "last_name": "Berg",
            },
            "latest_seen_at": "2027-01-15T08:00:00.25Z",
            "license_file": "FILE",
            "heartbeat_seconds": 3600,
            "process_heartbeat_seconds": 300,
            "trial": true,
            "refusal": {
                "reason": "new_reason",
                "license": {
                    "id": "lic00000000000001",
                    "name": "ATLAS Perpetual Desktop #0016",
                    "status": "expired",
                    "expired": true,
                    "expires_at": "2027-01-14T08:00:00Z",
                    "entitlements": [{ "code": "API_ACCESS", "name": "API Access" }],
                    "limits": { "max_devices": 6, "max_seats": null, "max_processes": null },
                    "verified_at": "2027-01-15T08:00:00Z",
                },
            },
        })
    );
    assert_eq!(store.load().await.unwrap(), Some(full_license()));
}

#[tokio::test]
async fn a_license_with_only_the_required_fields_is_loaded_again() {
    let store = store_with("");
    let mut license = StoredLicense::new(
        "KEY".to_owned(),
        None,
        datetime!(2027-01-15 08:00 UTC) + Duration::nanoseconds(1),
    );
    store.save(&license).await.unwrap();
    assert_eq!(
        stored_json(&store),
        json!({ "version": 1, "license_key": "KEY", "latest_seen_at": "2027-01-15T08:00:00.000000001Z" })
    );
    assert_eq!(store.load().await.unwrap().as_ref(), Some(&license));

    license.refusal = Some(StoredRefusal {
        reason: LicenseReason::LicenseNotFound,
        license: None,
    });
    store.save(&license).await.unwrap();
    assert_eq!(store.load().await.unwrap(), Some(license));
}

#[tokio::test]
async fn a_field_of_a_newer_version_is_kept_by_a_save() {
    let store = store_with(
        r#"{"version":1,"license_key":"KEY","latest_seen_at":"2027-01-15T08:00:00Z","license_file":"FILE","newer_field":{"a":[1,2]}}"#,
    );

    let mut license = store.load().await.unwrap().unwrap();
    license.license_file = None;
    license.trial = true;
    store.save(&license).await.unwrap();

    assert_eq!(
        stored_json(&store),
        json!({
            "version": 1,
            "license_key": "KEY",
            "latest_seen_at": "2027-01-15T08:00:00Z",
            "trial": true,
            "newer_field": { "a": [1, 2] },
        })
    );
}

#[tokio::test]
async fn a_value_that_cannot_be_read_is_an_error() {
    for value in [
        "",
        "null",
        "not json",
        r#"{"version":1,"license_key":"KEY""#,
        r#"{"license_key":"KEY","latest_seen_at":"2027-01-15T08:00:00Z"}"#,
        r#"{"version":2,"license_key":"KEY","latest_seen_at":"2027-01-15T08:00:00Z"}"#,
        r#"{"version":1,"license_key":"","latest_seen_at":"2027-01-15T08:00:00Z"}"#,
        r#"{"version":1,"latest_seen_at":"2027-01-15T08:00:00Z"}"#,
        r#"{"version":1,"license_key":"KEY"}"#,
        r#"{"version":1,"license_key":"KEY","latest_seen_at":"yesterday"}"#,
    ] {
        let result = store_with(value).load().await;

        assert!(
            matches!(result, Err(Error::StorageUnavailable(_))),
            "{value}: {result:?}"
        );
    }
}
