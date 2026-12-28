use std::pin::Pin;

use serde_json::{Value, json};
use time::macros::datetime;

use super::*;
use crate::{
    DeviceBinding, Entitlement, HeartbeatSettings, License, LicenseStatus, LicenseUser, Limits,
    ProcessBinding, ProcessHeartbeatSettings,
    details::DeviceDetails,
    test_server::{Signing, TestServer, test_now, with_test_nonce},
};

const VALID_BODY: &str = r#"{"valid":true,"status":"active","expired":false,"reason":null,"license":{"id":"lic00000000000001","name":"CIRRUS Team Floating Devices #0007","expires_at":"2026-12-20T00:00:00Z","activated_at":"2026-01-22T01:50:56Z"},"entitlements":[{"code":"API_ACCESS","name":"API Access"},{"code":"EXPORT_4K","name":"4K Export"}],"limits":{"max_devices":50,"max_seats":null,"max_processes":4},"device":{"id":"dev00000000000001","expires_at":"2026-09-26T13:44:45.123456789Z"},"heartbeat":{"required":true,"interval_seconds":3600,"grace_seconds":1800},"process":null,"process_heartbeat":{"tracked":true,"interval_seconds":300,"grace_seconds":null}}"#;

const LICENSE_NOT_FOUND_BODY: &str = r#"{"valid":false,"status":null,"expired":false,"reason":"license_not_found","license":null,"entitlements":[],"limits":null,"device":null,"heartbeat":null,"process":null,"process_heartbeat":null}"#;

const SUSPENDED_BODY: &str = r#"{"valid":false,"status":"suspended","expired":false,"reason":"suspended","license":{"id":"lic00000000000001","name":null,"expires_at":null,"activated_at":null},"entitlements":[],"limits":{"max_devices":null,"max_seats":null,"max_processes":null},"device":null,"heartbeat":{"required":false,"interval_seconds":null,"grace_seconds":null},"process":null,"process_heartbeat":{"tracked":false,"interval_seconds":null,"grace_seconds":null}}"#;

const TRIAL_BODY: &str = r#"{"valid":true,"status":"active","expired":false,"reason":null,"license":{"id":"lic00000000000001","name":null,"expires_at":"2027-01-29T08:00:00Z","activated_at":"2027-01-15T08:00:00Z","trial":true},"entitlements":[{"code":"EXPORT_4K","name":"4K Export"}],"limits":{"max_devices":1,"max_seats":null,"max_processes":null},"device":{"id":"dev00000000000001","expires_at":null},"heartbeat":{"required":false,"interval_seconds":null,"grace_seconds":null},"process":null,"process_heartbeat":{"tracked":false,"interval_seconds":null,"grace_seconds":null},"key":"TRIAL-7AB34-BAMJ7-SB9H4-QXJTT"}"#;

const TRIAL_REFUSED_BODY: &str = r#"{"valid":false,"status":null,"expired":false,"reason":"trial_not_enabled","license":null,"entitlements":[],"limits":null,"device":null,"heartbeat":null,"process":null,"process_heartbeat":null,"key":null}"#;

const SPAWNED_BODY: &str = r#"{"valid":true,"status":"active","expired":false,"reason":null,"license":{"id":"lic00000000000001","name":"CIRRUS Team Floating Devices #0007","expires_at":"2026-12-20T00:00:00Z","activated_at":"2026-01-22T01:50:56Z"},"entitlements":[],"limits":{"max_devices":50,"max_seats":25,"max_processes":4},"device":{"id":"dev00000000000001","expires_at":"2026-09-26T14:50:43Z"},"heartbeat":{"required":true,"interval_seconds":3600,"grace_seconds":1800},"process":{"id":"prc00000000000001","pid":"4242","expires_at":"2026-09-26T13:27:43.5Z"},"process_heartbeat":{"tracked":true,"interval_seconds":300,"grace_seconds":120}}"#;

const RELEASED_BODY: &str = r#"{"released":true,"reason":null}"#;
const CHECKED_OUT_BODY: &str = r#"{"valid":true,"reason":null,"certificate":"-----BEGIN SEATIFY LICENSE FILE-----\nZmlsZQ==\n-----END SEATIFY LICENSE FILE-----\n","issued":"2027-01-15T08:00:00Z","expires_at":"2027-02-14T08:00:00Z","ttl":2592000}"#;
const EXITED_BODY: &str = r#"{"exited":true,"reason":null}"#;

type Call = for<'a> fn(
    &'a LicenseClient,
    Option<Device>,
) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>>;

struct Endpoint {
    path: &'static str,
    answer: &'static str,
    sends_details: bool,
    has_key: bool,
    has_process: bool,
    call: Call,
}

macro_rules! call {
    ($method:ident, $request:expr) => {
        |client, device| {
            Box::pin(async move {
                let mut request = $request;
                request.device = device;
                client.$method(request).await.map(drop)
            })
        }
    };
}

const ENDPOINTS: [Endpoint; 9] = [
    Endpoint {
        path: "/v1/licenses/claim",
        answer: VALID_BODY,
        sends_details: true,
        has_key: true,
        has_process: false,
        call: call!(claim, ClaimRequest::new("ATLAS-KEY")),
    },
    Endpoint {
        path: "/v1/licenses/validate",
        answer: VALID_BODY,
        sends_details: true,
        has_key: true,
        has_process: false,
        call: call!(validate, LicenseRequest::new("ATLAS-KEY")),
    },
    Endpoint {
        path: "/v1/licenses/heartbeat",
        answer: VALID_BODY,
        sends_details: true,
        has_key: true,
        has_process: false,
        call: call!(heartbeat, LicenseRequest::new("ATLAS-KEY")),
    },
    Endpoint {
        path: "/v1/licenses/release",
        answer: RELEASED_BODY,
        sends_details: false,
        has_key: true,
        has_process: false,
        call: call!(release, LicenseRequest::new("ATLAS-KEY")),
    },
    Endpoint {
        path: "/v1/licenses/check-out",
        answer: CHECKED_OUT_BODY,
        sends_details: true,
        has_key: true,
        has_process: false,
        call: call!(check_out, LicenseRequest::new("ATLAS-KEY")),
    },
    Endpoint {
        path: "/v1/licenses/start-trial",
        answer: TRIAL_BODY,
        sends_details: true,
        has_key: false,
        has_process: false,
        call: call!(start_trial, StartTrialRequest::new()),
    },
    Endpoint {
        path: "/v1/processes/spawn",
        answer: SPAWNED_BODY,
        sends_details: false,
        has_key: true,
        has_process: true,
        call: call!(spawn_process, ProcessRequest::new("ATLAS-KEY")),
    },
    Endpoint {
        path: "/v1/processes/heartbeat",
        answer: SPAWNED_BODY,
        sends_details: false,
        has_key: true,
        has_process: true,
        call: call!(process_heartbeat, ProcessRequest::new("ATLAS-KEY")),
    },
    Endpoint {
        path: "/v1/processes/exit",
        answer: EXITED_BODY,
        sends_details: false,
        has_key: true,
        has_process: true,
        call: call!(exit_process, ProcessRequest::new("ATLAS-KEY")),
    },
];

impl Endpoint {
    fn server(&self) -> TestServer {
        server(self.path, self.answer)
    }

    fn expected_body(&self, device: Value) -> Value {
        let mut body = json!({ "device": device });
        if self.has_key {
            body["key"] = json!("ATLAS-KEY");
        }
        if self.has_process {
            body["process"] = json!({ "pid": std::process::id().to_string() });
        }
        body
    }
}

fn server(path: &'static str, body: impl Into<String>) -> TestServer {
    // The answers of the tests live as long as the test program.
    let body: &'static str = body.into().leak();
    TestServer::new(move |_| {
        Ok(Signing {
            method: "post",
            target: path,
            body,
            ..Signing::ping()
        }
        .sign())
    })
}

async fn validate(body: impl Into<String>) -> Result<LicenseCheck, Error> {
    server("/v1/licenses/validate", body)
        .client()
        .validate(LicenseRequest::new("ATLAS-KEY"))
        .await
}

async fn start_trial(body: impl Into<String>) -> Result<TrialStart, Error> {
    server("/v1/licenses/start-trial", body)
        .client()
        .start_trial(StartTrialRequest::new())
        .await
}

fn replaced(body: &str, from: &str, to: &str) -> String {
    assert!(body.contains(from), "The body does not have {from}.");
    body.replacen(from, to, 1)
}

#[tokio::test]
async fn an_endpoint_posts_the_key_and_the_device_of_the_client() {
    for endpoint in ENDPOINTS {
        let server = endpoint.server();
        (endpoint.call)(&server.client(), None).await.unwrap();

        {
            let requests = server.requests.lock().unwrap();
            assert_eq!(requests[0].method(), "POST");
            assert_eq!(
                requests[0].uri().to_string(),
                format!("https://license.seatify.test{}", endpoint.path)
            );
        }
        assert_eq!(server.header(0, "content-type"), "application/json");
        assert_eq!(server.header(0, "seatify-publishable-key"), "sfy_pk_test");
        let device = json!({ "fingerprint": "test-fingerprint", "hostname": "test-mac" });
        assert_eq!(server.body(0), endpoint.expected_body(device));
    }
}

#[tokio::test]
async fn the_device_of_the_request_is_sent_instead_of_the_device_of_the_client() {
    for endpoint in ENDPOINTS {
        let server = endpoint.server();
        (endpoint.call)(&server.client(), Some(Device::new("other")))
            .await
            .unwrap();

        assert_eq!(
            server.body(0),
            endpoint.expected_body(json!({ "fingerprint": "other" }))
        );
    }
}

#[tokio::test]
async fn a_function_can_return_the_device() {
    for endpoint in ENDPOINTS {
        let server = endpoint.server();
        let client = server
            .builder()
            .device(|| Ok(Device::new("from-a-function")))
            .build()
            .unwrap();
        (endpoint.call)(&with_test_nonce(client), None)
            .await
            .unwrap();

        assert_eq!(server.body(0)["device"]["fingerprint"], "from-a-function");
    }
}

#[tokio::test]
async fn an_error_of_the_device_reaches_the_caller_and_no_request_is_sent() {
    for endpoint in ENDPOINTS {
        let server = endpoint.server();
        let client = server
            .builder()
            .device(|| Err(Error::fingerprint_unavailable("the function failed")))
            .build()
            .unwrap();

        let result = (endpoint.call)(&client, None).await;

        assert!(
            matches!(&result, Err(Error::FingerprintUnavailable(cause)) if cause.to_string() == "the function failed"),
            "{}: {result:?}",
            endpoint.path
        );
        assert!(server.requests.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn an_answer_of_another_path_is_refused() {
    for endpoint in ENDPOINTS {
        let server = server("/v1/licenses/other", endpoint.answer);
        let result = (endpoint.call)(&server.client(), None).await;
        assert!(
            matches!(result, Err(Error::InvalidSignature)),
            "{}: {result:?}",
            endpoint.path
        );
    }
}

#[tokio::test]
async fn an_answer_without_its_required_fields_is_unreadable() {
    for endpoint in ENDPOINTS {
        let result = (endpoint.call)(&server(endpoint.path, "{}").client(), None).await;
        assert!(
            matches!(result, Err(Error::UnreadableAnswer)),
            "{}: {result:?}",
            endpoint.path
        );
    }

    let changes = [
        (r#""valid":true,"#, ""),
        (r#""expired":false,"#, ""),
        (r#""id":"lic00000000000001","#, ""),
        (r#""code":"API_ACCESS","#, ""),
        (r#""id":"dev00000000000001","#, ""),
        (r#""required":true,"#, ""),
        (r#""tracked":true,"#, ""),
        ("2026-12-20T00:00:00Z", "20 December 2026"),
        (r#""interval_seconds":3600"#, r#""interval_seconds":-1"#),
    ];
    for (from, to) in changes {
        let result = validate(replaced(VALID_BODY, from, to)).await;
        assert!(
            matches!(result, Err(Error::UnreadableAnswer)),
            "{from}: {result:?}"
        );
    }
}

#[tokio::test]
async fn an_endpoint_sends_the_chosen_details() {
    let details = Details {
        device: DeviceDetails {
            platform: Some("darwin"),
            platform_version: Some("15.2".into()),
            arch: Some("arm64".into()),
            model: Some("Mac15,3".into()),
        },
        app: AppDetails {
            version: Some("2.4.1".into()),
            build: Some("812".into()),
            locale: Some("de-DE".into()),
        },
    };

    for endpoint in ENDPOINTS {
        let server = endpoint.server();
        let mut client = server.client();
        client.details = OnceLock::from(details.clone());
        (endpoint.call)(&client, None).await.unwrap();

        let mut device = json!({ "fingerprint": "test-fingerprint", "hostname": "test-mac" });
        if endpoint.sends_details {
            device["platform"] = json!("darwin");
            device["platform_version"] = json!("15.2");
            device["arch"] = json!("arm64");
            device["model"] = json!("Mac15,3");
        }
        let mut expected = endpoint.expected_body(device);
        if endpoint.sends_details {
            expected["app"] = json!({ "version": "2.4.1", "build": "812", "locale": "de-DE" });
        }
        assert_eq!(server.body(0), expected);
    }
}

#[tokio::test]
async fn the_builder_passes_the_version_and_the_build_of_the_application() {
    let server = server("/v1/licenses/validate", VALID_BODY);
    let client = server
        .builder()
        .app_version("2.4.1")
        .app_build("812")
        .build()
        .unwrap();
    with_test_nonce(client)
        .validate(LicenseRequest::new("ATLAS-KEY"))
        .await
        .unwrap();

    assert_eq!(
        server.body(0)["app"],
        json!({ "version": "2.4.1", "build": "812" })
    );
}

#[tokio::test]
async fn a_license_key_is_trimmed_and_changed_to_upper_case() {
    let server = server("/v1/licenses/claim", VALID_BODY);
    server
        .client()
        .claim(ClaimRequest::new(" atlas-key\n"))
        .await
        .unwrap();

    assert_eq!(server.body(0)["key"], "ATLAS-KEY");
}

#[tokio::test]
async fn a_user_is_sent_with_the_fields_that_are_set() {
    let user = LicenseUser::new("user-42")
        .email("ada@example.com")
        .last_name("Lovelace");
    let expected =
        json!({ "external_ref": "user-42", "email": "ada@example.com", "last_name": "Lovelace" });

    let claim = server("/v1/licenses/claim", VALID_BODY);
    claim
        .client()
        .claim(ClaimRequest::new("ATLAS-KEY").user(user.clone()))
        .await
        .unwrap();
    assert_eq!(claim.body(0)["user"], expected);

    let trial = server("/v1/licenses/start-trial", TRIAL_BODY);
    trial
        .client()
        .start_trial(StartTrialRequest::new().user(user.first_name("Ada")))
        .await
        .unwrap();
    assert_eq!(trial.body(0)["user"]["first_name"], "Ada");
}

#[tokio::test]
async fn the_process_id_of_the_request_is_sent() {
    let server = server("/v1/processes/spawn", SPAWNED_BODY);
    server
        .client()
        .spawn_process(ProcessRequest::new("CIRRUS-KEY").process_id("worker-1"))
        .await
        .unwrap();

    assert_eq!(server.body(0)["process"], json!({ "pid": "worker-1" }));
}

#[tokio::test]
async fn a_valid_answer_has_every_value() {
    let expected = LicenseCheck {
        valid: true,
        status: Some(LicenseStatus::Active),
        expired: false,
        reason: None,
        license: Some(License {
            id: "lic00000000000001".into(),
            name: Some("CIRRUS Team Floating Devices #0007".into()),
            expires_at: Some(datetime!(2026-12-20 00:00 UTC)),
            activated_at: Some(datetime!(2026-01-22 01:50:56 UTC)),
            trial: false,
        }),
        entitlements: vec![
            Entitlement {
                code: "API_ACCESS".into(),
                name: "API Access".into(),
            },
            Entitlement {
                code: "EXPORT_4K".into(),
                name: "4K Export".into(),
            },
        ],
        limits: Some(Limits {
            max_devices: Some(50),
            max_seats: None,
            max_processes: Some(4),
        }),
        device: Some(DeviceBinding {
            id: "dev00000000000001".into(),
            expires_at: Some(datetime!(2026-09-26 13:44:45.123456789 UTC)),
        }),
        heartbeat: Some(HeartbeatSettings {
            required: true,
            interval: Some(Duration::from_secs(3600)),
            grace: Some(Duration::from_secs(1800)),
        }),
        process: None,
        process_heartbeat: Some(ProcessHeartbeatSettings {
            tracked: true,
            interval: Some(Duration::from_secs(300)),
            grace: None,
        }),
        signed_at: test_now(),
    };

    assert_eq!(validate(VALID_BODY).await.unwrap(), expected);
}

#[tokio::test]
async fn an_unknown_key_has_only_the_reason() {
    let expected = LicenseCheck {
        valid: false,
        status: None,
        expired: false,
        reason: Some(LicenseReason::LicenseNotFound),
        license: None,
        entitlements: Vec::new(),
        limits: None,
        device: None,
        heartbeat: None,
        process: None,
        process_heartbeat: None,
        signed_at: test_now(),
    };

    assert_eq!(validate(LICENSE_NOT_FOUND_BODY).await.unwrap(), expected);
}

#[tokio::test]
async fn a_suspended_license_has_its_status_and_no_device() {
    let check = validate(SUSPENDED_BODY).await.unwrap();

    assert!(!check.valid);
    assert_eq!(check.status, Some(LicenseStatus::Suspended));
    assert_eq!(check.reason, Some(LicenseReason::Suspended));
    assert_eq!(check.license.unwrap().name, None);
    assert_eq!(check.device, None);
}

#[tokio::test]
async fn a_new_status_and_a_new_reason_are_kept() {
    let check = validate(SUSPENDED_BODY.replace(r#""suspended""#, r#""archived""#))
        .await
        .unwrap();

    assert!(!check.valid);
    assert_eq!(
        check.status,
        Some(LicenseStatus::Unknown("archived".into()))
    );
    assert_eq!(check.reason.unwrap().as_str(), "archived");
}

#[test]
fn a_reason_has_the_text_of_the_api() {
    let reason = LicenseReason::from("device_limit_reached".to_owned());

    assert_eq!(reason, LicenseReason::DeviceLimitReached);
    assert_eq!(reason.to_string(), "device_limit_reached");
}

#[tokio::test]
async fn a_started_trial_has_the_key_and_the_check() {
    let start = start_trial(TRIAL_BODY).await.unwrap();

    assert_eq!(
        start.license_key.as_deref(),
        Some("TRIAL-7AB34-BAMJ7-SB9H4-QXJTT")
    );
    assert!(start.check.valid);
    assert!(start.check.license.unwrap().trial);
    assert_eq!(start.check.signed_at, test_now());
}

#[tokio::test]
async fn a_valid_trial_without_a_key_is_unreadable() {
    let body = replaced(TRIAL_BODY, r#""TRIAL-7AB34-BAMJ7-SB9H4-QXJTT""#, "null");
    let result = start_trial(body).await;

    assert!(matches!(result, Err(Error::UnreadableAnswer)), "{result:?}");
}

#[tokio::test]
async fn an_ended_trial_has_the_key_and_the_reason() {
    let body = replaced(
        TRIAL_BODY,
        r#""valid":true,"status":"active","expired":false,"reason":null"#,
        r#""valid":false,"status":"expired","expired":true,"reason":"expired""#,
    );
    let start = start_trial(body).await.unwrap();

    assert!(start.license_key.is_some());
    assert!(!start.check.valid && start.check.expired);
    assert_eq!(start.check.reason, Some(LicenseReason::Expired));
    assert_eq!(start.check.status, Some(LicenseStatus::Expired));
}

#[tokio::test]
async fn a_refused_trial_start_has_no_key_and_no_license() {
    for reason in [
        LicenseReason::TrialNotEnabled,
        LicenseReason::TrialLimitReached,
    ] {
        let body = replaced(TRIAL_REFUSED_BODY, "trial_not_enabled", reason.as_str());
        let start = start_trial(body).await.unwrap();

        assert_eq!(start.license_key, None);
        assert_eq!(start.check.reason, Some(reason));
        assert_eq!(start.check.license, None);
    }
}

#[tokio::test]
async fn a_release_returns_the_result() {
    let refused = r#"{"released":false,"reason":"not_claimed"}"#;
    for (body, released, reason) in [
        (RELEASED_BODY, true, None),
        (refused, false, Some(LicenseReason::NotClaimed)),
    ] {
        let release = server("/v1/licenses/release", body)
            .client()
            .release(LicenseRequest::new("ATLAS-KEY"))
            .await
            .unwrap();
        let expected = LicenseRelease {
            released,
            reason,
            signed_at: test_now(),
        };
        assert_eq!(release, expected);
    }
}

async fn check_out(body: impl Into<String>) -> Result<LicenseCheckOut, Error> {
    server("/v1/licenses/check-out", body)
        .client()
        .check_out(LicenseRequest::new("ATLAS-KEY"))
        .await
}

#[tokio::test]
async fn a_check_out_returns_the_license_file() {
    let expected = LicenseCheckOut {
        valid: true,
        reason: None,
        license_file: Some(
            "-----BEGIN SEATIFY LICENSE FILE-----\nZmlsZQ==\n-----END SEATIFY LICENSE FILE-----\n"
                .into(),
        ),
        issued_at: Some(datetime!(2027-01-15 08:00 UTC)),
        expires_at: Some(datetime!(2027-02-14 08:00 UTC)),
        ttl: Some(Duration::from_secs(2_592_000)),
        signed_at: test_now(),
    };

    assert_eq!(check_out(CHECKED_OUT_BODY).await.unwrap(), expected);
}

#[tokio::test]
async fn a_refused_check_out_has_only_the_reason() {
    let refused = r#"{"valid":false,"reason":"suspended","certificate":null,"issued":null,"expires_at":null,"ttl":null}"#;
    let expected = LicenseCheckOut {
        valid: false,
        reason: Some(LicenseReason::Suspended),
        license_file: None,
        issued_at: None,
        expires_at: None,
        ttl: None,
        signed_at: test_now(),
    };

    assert_eq!(check_out(refused).await.unwrap(), expected);
}

#[tokio::test]
async fn a_valid_check_out_without_a_part_of_the_file_is_unreadable() {
    for field in ["certificate", "issued", "expires_at", "ttl"] {
        let mut body: Value = serde_json::from_str(CHECKED_OUT_BODY).unwrap();
        body[field] = Value::Null;
        let result = check_out(body.to_string()).await;
        assert!(
            matches!(result, Err(Error::UnreadableAnswer)),
            "{field}: {result:?}"
        );
    }
}

#[tokio::test]
async fn an_exit_returns_the_result() {
    let refused = r#"{"exited":false,"reason":"process_not_spawned"}"#;
    for (body, exited, reason) in [
        (EXITED_BODY, true, None),
        (refused, false, Some(LicenseReason::ProcessNotSpawned)),
    ] {
        let exit = server("/v1/processes/exit", body)
            .client()
            .exit_process(ProcessRequest::new("CIRRUS-KEY"))
            .await
            .unwrap();
        let expected = ProcessExit {
            exited,
            reason,
            signed_at: test_now(),
        };
        assert_eq!(exit, expected);
    }
}

#[tokio::test]
async fn a_spawn_returns_the_process() {
    let check = server("/v1/processes/spawn", SPAWNED_BODY)
        .client()
        .spawn_process(ProcessRequest::new("CIRRUS-KEY"))
        .await
        .unwrap();

    let process = ProcessBinding {
        id: "prc00000000000001".into(),
        process_id: "4242".into(),
        expires_at: datetime!(2026-09-26 13:27:43.5 UTC),
    };
    assert!(check.valid);
    assert_eq!(check.process, Some(process));
    assert_eq!(
        check.process_heartbeat.unwrap().grace,
        Some(Duration::from_secs(120))
    );
}

#[tokio::test]
async fn a_full_device_refuses_the_spawn_and_keeps_the_binding() {
    let body = replaced(
        SPAWNED_BODY,
        r#""valid":true,"status":"active","expired":false,"reason":null"#,
        r#""valid":false,"status":"active","expired":false,"reason":"process_limit_reached""#,
    );
    let process =
        r#"{"id":"prc00000000000001","pid":"4242","expires_at":"2026-09-26T13:27:43.5Z"}"#;
    let check = server("/v1/processes/spawn", replaced(&body, process, "null"))
        .client()
        .spawn_process(ProcessRequest::new("CIRRUS-KEY"))
        .await
        .unwrap();

    assert!(!check.valid);
    assert_eq!(check.reason, Some(LicenseReason::ProcessLimitReached));
    assert_eq!(check.process, None);
    assert!(check.device.is_some());
}
