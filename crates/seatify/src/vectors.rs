use std::{collections::HashMap, fs, path::PathBuf, time::Duration};

use http::{HeaderMap, Method, Response};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use time::{
    OffsetDateTime,
    format_description::well_known::{Rfc2822, Rfc3339},
};

use crate::{
    Architecture, ClaimRequest, Device, DistributionClient, Error, LicenseCheck, LicenseClient,
    LicenseFileAlgorithm, LicenseFileContents, LicenseReason, LicenseRequest, LicenseStatus,
    LicenseUser, OpenLicenseFileRequest, Platform, ProcessRequest, StartTrialRequest, UpdateCheck,
    UpdateRequest, open_license_file,
    response_verifier::{ResponseVerifier, SentRequest},
    signing_keys::SigningKeys,
    test_server::TestServer,
};

#[derive(Deserialize)]
struct VectorRequest {
    method: String,
    url: String,
    #[serde(default)]
    publishable_key: String,
    license_key: Option<String>,
    signing_key_id: String,
    nonce: String,
    #[serde(default)]
    body: Value,
}

#[derive(Clone, Deserialize)]
struct VectorResponse {
    status: u16,
    headers: HashMap<String, String>,
    body: String,
}

impl VectorResponse {
    fn header_map(&self) -> HeaderMap {
        (&self.headers).try_into().unwrap()
    }
}

#[derive(Deserialize)]
struct RecordedVector {
    request: VectorRequest,
    signing_public_key: String,
    response: VectorResponse,
}

#[derive(Deserialize)]
struct AnswerVector {
    request: VectorRequest,
    signing_keys: HashMap<String, String>,
    response: VectorResponse,
    expected: ExpectedAnswer,
}

#[derive(Deserialize)]
struct ExpectedAnswer {
    error: Option<String>,
    #[serde(with = "time::serde::rfc3339::option")]
    signed_at: Option<OffsetDateTime>,
}

#[derive(Deserialize)]
struct LicenseFileVector {
    license_file: String,
    license_key: String,
    signing_keys: HashMap<String, String>,
    algorithm: String,
    fingerprint: Option<String>,
    expected: ExpectedLicenseFile,
}

#[derive(Deserialize)]
struct ExpectedLicenseFile {
    error: Option<String>,
    contents: Value,
}

fn vectors_folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/vectors")
}

pub(crate) fn vectors<T: DeserializeOwned>(folder: &str) -> Vec<(String, T)> {
    let vectors: Vec<_> = fs::read_dir(vectors_folder().join(folder))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .map(|path| {
            let vector = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            (
                path.file_stem().unwrap().to_str().unwrap().to_owned(),
                vector,
            )
        })
        .collect();

    assert!(!vectors.is_empty(), "The folder has no test data.");
    vectors
}

fn client(
    request: &VectorRequest,
    signing_keys: &HashMap<String, String>,
    response: &VectorResponse,
) -> LicenseClient {
    let response = response.clone();
    let (method, url, body) = (
        request.method.clone(),
        request.url.clone(),
        request.body.clone(),
    );
    let headers = [
        ("seatify-publishable-key", request.publishable_key.clone()),
        ("seatify-signing-key", request.signing_key_id.clone()),
        ("seatify-nonce", request.nonce.clone()),
    ];
    let server = TestServer::new(move |sent| {
        assert_eq!(
            (sent.method().as_str(), sent.uri().to_string()),
            (method.as_str(), url.clone())
        );
        for (name, value) in &headers {
            assert_eq!(sent.headers()[*name], value.as_str());
        }
        if body.is_null() {
            assert!(sent.body().is_empty());
        } else {
            assert_eq!(serde_json::from_slice::<Value>(sent.body())?, body);
        }

        let mut answer = Response::new(response.body.clone().into_bytes());
        *answer.status_mut() = response.status.try_into()?;
        *answer.headers_mut() = response.header_map();
        Ok(answer)
    });

    let mut builder = LicenseClient::builder(&request.publishable_key)
        .base_url(request.url.split_once("/v1/").unwrap().0)
        .omit_platform()
        .transport(server);
    let device = &request.body["device"];
    if let Some(fingerprint) = device["fingerprint"].as_str() {
        let mut sent = Device::new(fingerprint);
        sent.hostname = device["hostname"].as_str().map(str::to_owned);
        builder = builder.device(sent);
    }
    for (key_id, public_key) in signing_keys {
        builder = builder.older_signing_key(key_id, public_key);
    }
    let mut client = builder
        .signing_key(
            &request.signing_key_id,
            &signing_keys[&request.signing_key_id],
        )
        .build()
        .unwrap();

    let nonce = request.nonce.clone();
    client.api.new_nonce = Box::new(move || Ok(nonce.clone()));
    client
}

#[tokio::test]
async fn shared_answers() {
    for (name, vector) in vectors::<AnswerVector>("answers") {
        let result = client(&vector.request, &vector.signing_keys, &vector.response)
            .ping()
            .await;

        match vector.expected.error.as_deref() {
            None => assert_eq!(
                Some(result.unwrap().signed_at),
                vector.expected.signed_at,
                "{name}"
            ),
            Some("invalidSignature") => {
                assert!(
                    matches!(result, Err(Error::InvalidSignature)),
                    "{name}: {result:?}"
                );
            }
            Some(error) => panic!("The test does not know the error {error} of {name}."),
        }
    }
}

#[test]
fn recorded_signatures() {
    for (name, vector) in vectors::<RecordedVector>("recorded") {
        if !name.contains("-200") {
            continue;
        }

        let VectorRequest {
            method,
            url,
            signing_key_id,
            nonce,
            ..
        } = vector.request;
        let signing_keys = HashMap::from([(signing_key_id, vector.signing_public_key)]);
        let verifier = ResponseVerifier {
            signing_keys: SigningKeys::new(signing_keys).unwrap(),
            max_clock_skew: None,
        };
        let (method, url) = (method.parse::<Method>().unwrap(), url.parse().unwrap());
        let verify = |nonce: &str| {
            verifier.verify(
                &SentRequest {
                    method: &method,
                    url: &url,
                    nonce,
                },
                &vector.response.header_map(),
                vector.response.body.as_bytes(),
                OffsetDateTime::now_utc(),
            )
        };

        let date = OffsetDateTime::parse(&vector.response.headers["date"], &Rfc2822).unwrap();
        assert_eq!(verify(&nonce).unwrap(), date, "{name}");
        assert!(
            matches!(verify("other-nonce"), Err(Error::InvalidSignature)),
            "{name}"
        );
    }
}

#[tokio::test]
async fn recorded_pings() {
    let mut results = HashMap::new();
    for (name, vector) in vectors::<RecordedVector>("recorded") {
        if name.starts_with("ping-") {
            let signing_keys = HashMap::from([(
                vector.request.signing_key_id.clone(),
                vector.signing_public_key,
            )]);
            let result = client(&vector.request, &signing_keys, &vector.response)
                .ping()
                .await;
            results.insert(name, result);
        }
    }

    assert_eq!(results.len(), 3);
    let product = &results["ping-200"].as_ref().unwrap().product;
    assert_eq!(
        (
            product.id.as_str(),
            product.name.as_str(),
            product.code.as_str()
        ),
        ("y7gpv08uebd0aqsn", "Atlas Server", "ATLAS")
    );
    assert!(matches!(
        &results["ping-400-unknown-signing-key"],
        Err(Error::InvalidRequest { message, .. }) if message == "The signing key is not known."
    ));
    assert!(matches!(
        &results["ping-401"],
        Err(Error::InvalidPublishableKey)
    ));
}

fn recorded_vector(name: &str) -> RecordedVector {
    let path = vectors_folder().join(format!("recorded/{name}.json"));
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn recorded(name: &str) -> (LicenseClient, RecordedVector) {
    let vector = recorded_vector(name);
    let signing_keys = HashMap::from([(
        vector.request.signing_key_id.clone(),
        vector.signing_public_key.clone(),
    )]);

    (
        client(&vector.request, &signing_keys, &vector.response),
        vector,
    )
}

fn recorded_key(body: &Value) -> &str {
    body["key"].as_str().unwrap()
}

fn recorded_process(body: &Value) -> ProcessRequest {
    ProcessRequest::new(recorded_key(body)).process_id(body["process"]["pid"].as_str().unwrap())
}

fn recorded_user(body: &Value) -> Option<LicenseUser> {
    let user = &body["user"];
    let text = |name: &str| user[name].as_str().map(str::to_owned);

    let mut sent = LicenseUser::new(text("external_ref")?);
    sent.email = text("email");
    sent.first_name = text("first_name");
    sent.last_name = text("last_name");
    Some(sent)
}

struct ExpectedCheck {
    reason: Option<LicenseReason>,
    license_name: Option<&'static str>,
    has_license: bool,
    has_device: bool,
    process_id: Option<&'static str>,
}

const VALID: ExpectedCheck = ExpectedCheck {
    reason: None,
    license_name: None,
    has_license: true,
    has_device: true,
    process_id: None,
};

#[track_caller]
fn assert_check(check: &LicenseCheck, expected: &ExpectedCheck) {
    assert_eq!(check.valid, expected.reason.is_none());
    assert_eq!(check.reason, expected.reason);
    assert_eq!(
        check.status,
        expected.has_license.then_some(LicenseStatus::Active)
    );
    assert_eq!(check.license.is_some(), expected.has_license);
    assert_eq!(
        check
            .license
            .as_ref()
            .and_then(|license| license.name.as_deref()),
        expected.license_name
    );
    assert_eq!(check.device.is_some(), expected.has_device);
    assert_eq!(
        check
            .process
            .as_ref()
            .map(|process| process.process_id.as_str()),
        expected.process_id
    );
}

#[tokio::test]
async fn recorded_license_checks() {
    let annual = ExpectedCheck {
        license_name: Some("ATLAS Annual Subscription #0017"),
        ..VALID
    };

    let (
        client,
        RecordedVector {
            request: VectorRequest { body, .. },
            ..
        },
    ) = recorded("claim-200");
    let mut request = ClaimRequest::new(recorded_key(&body));
    request.user = recorded_user(&body);
    assert_check(&client.claim(request).await.unwrap(), &annual);

    for (file, expected) in [
        ("validate-200", annual),
        ("validate-200-trial", VALID),
        (
            "validate-200-license-not-found",
            ExpectedCheck {
                reason: Some(LicenseReason::LicenseNotFound),
                has_license: false,
                has_device: false,
                ..VALID
            },
        ),
    ] {
        let (
            client,
            RecordedVector {
                request: VectorRequest { body, .. },
                ..
            },
        ) = recorded(file);
        let request = LicenseRequest::new(recorded_key(&body));
        assert_check(&client.validate(request).await.unwrap(), &expected);
    }

    let (
        client,
        RecordedVector {
            request: VectorRequest { body, .. },
            ..
        },
    ) = recorded("heartbeat-200-not-required");
    let request = LicenseRequest::new(recorded_key(&body));
    assert_check(
        &client.heartbeat(request).await.unwrap(),
        &ExpectedCheck {
            reason: Some(LicenseReason::HeartbeatNotRequired),
            license_name: Some("ATLAS Annual Subscription #0017"),
            has_device: false,
            ..VALID
        },
    );
}

#[tokio::test]
async fn recorded_process_checks() {
    let floating = |reason: Option<LicenseReason>| ExpectedCheck {
        license_name: Some("CIRRUS Team Floating Devices #0007"),
        process_id: reason.is_none().then_some("1001"),
        reason,
        ..VALID
    };

    for (file, reason) in [
        ("spawn-200", None),
        (
            "spawn-200-process-limit-reached",
            Some(LicenseReason::ProcessLimitReached),
        ),
    ] {
        let (
            client,
            RecordedVector {
                request: VectorRequest { body, .. },
                ..
            },
        ) = recorded(file);
        let check = client.spawn_process(recorded_process(&body)).await.unwrap();
        assert_check(&check, &floating(reason));
    }

    for (file, reason) in [
        ("process-heartbeat-200", None),
        (
            "process-heartbeat-200-process-not-spawned",
            Some(LicenseReason::ProcessNotSpawned),
        ),
    ] {
        let (
            client,
            RecordedVector {
                request: VectorRequest { body, .. },
                ..
            },
        ) = recorded(file);
        let check = client
            .process_heartbeat(recorded_process(&body))
            .await
            .unwrap();
        assert_check(&check, &floating(reason));
    }

    for (file, reason) in [
        ("exit-200", None),
        (
            "exit-200-process-not-spawned",
            Some(LicenseReason::ProcessNotSpawned),
        ),
    ] {
        let (
            client,
            RecordedVector {
                request: VectorRequest { body, .. },
                ..
            },
        ) = recorded(file);
        let exit = client.exit_process(recorded_process(&body)).await.unwrap();
        assert_eq!((exit.exited, exit.reason), (reason.is_none(), reason));
    }
}

#[tokio::test]
async fn recorded_trial_starts() {
    let started = Some("TRIAL-HPXVK-WYZDZ-ZVS24-H36SD-Z4J8Z");
    let ended = Some("TRIAL-PA27T-S39ST-2827P-T7Z4W-A63PX");

    for (file, license_key, reason) in [
        ("start-trial-200", started, None),
        ("start-trial-200-again", started, None),
        (
            "start-trial-200-expired",
            ended,
            Some(LicenseReason::Expired),
        ),
        (
            "start-trial-200-trial-not-enabled",
            None,
            Some(LicenseReason::TrialNotEnabled),
        ),
    ] {
        let (
            client,
            RecordedVector {
                request: VectorRequest { body, .. },
                ..
            },
        ) = recorded(file);
        let mut request = StartTrialRequest::new();
        request.user = recorded_user(&body);
        let start = client.start_trial(request).await.unwrap();

        assert_eq!(start.license_key.as_deref(), license_key, "{file}");
        assert_eq!(start.check.valid, reason.is_none(), "{file}");
        assert_eq!(start.check.reason, reason, "{file}");
        assert!(
            start.check.license.is_none_or(|license| license.trial),
            "{file}"
        );
    }
}

#[tokio::test]
async fn recorded_releases() {
    for (file, reason) in [
        ("release-200", None),
        ("release-200-not-claimed", Some(LicenseReason::NotClaimed)),
        (
            "release-200-release-not-allowed",
            Some(LicenseReason::ReleaseNotAllowed),
        ),
    ] {
        let (
            client,
            RecordedVector {
                request: VectorRequest { body, .. },
                ..
            },
        ) = recorded(file);
        let request = LicenseRequest::new(recorded_key(&body));
        let release = client.release(request).await.unwrap();
        assert_eq!(
            (release.released, release.reason),
            (reason.is_none(), reason),
            "{file}"
        );
    }
}

// The contents are written as the JSON of the file again, so the test compares every value with the test data
// and does not use the reader of the SDK for the expected values.
fn contents_json(contents: &LicenseFileContents) -> Value {
    let date = |date: Option<OffsetDateTime>| date.map(|date| date.format(&Rfc3339).unwrap());
    let seconds = |duration: Option<Duration>| duration.map(|duration| duration.as_secs());
    let (meta, license) = (&contents.meta, &contents.license);

    let mut json = json!({
        "meta": {
            "issued": date(Some(meta.issued_at)),
            "expiry": date(Some(meta.expires_at)),
            "ttl": meta.ttl.as_secs(),
            "scope": meta
                .scope
                .as_ref()
                .map(|scope| json!({ "fingerprint_hash": scope.fingerprint_hash })),
        },
        "license": {
            "id": license.id,
            "name": license.name,
            "key_hash": license.key_hash,
            "expires_at": date(license.expires_at),
            "activated_at": date(license.activated_at),
            "status": license.status.as_str(),
            "expired": license.expired,
            "trial": license.trial,
        },
        "limits": {
            "max_devices": contents.limits.max_devices,
            "max_seats": contents.limits.max_seats,
            "max_processes": contents.limits.max_processes,
        },
        "entitlements": contents
            .entitlements
            .iter()
            .map(|entitlement| json!({ "code": entitlement.code, "name": entitlement.name }))
            .collect::<Vec<_>>(),
        "heartbeat": {
            "required": contents.heartbeat.required,
            "interval_seconds": seconds(contents.heartbeat.interval),
            "grace_seconds": seconds(contents.heartbeat.grace),
        },
        "expiration": {
            "strategy": contents.expiration.strategy.as_str(),
            "grace_period_seconds": seconds(contents.expiration.grace_period),
        },
    });
    if let Some(processes) = &contents.process_heartbeat {
        json["process_heartbeat"] = json!({
            "tracked": processes.tracked,
            "interval_seconds": seconds(processes.interval),
            "grace_seconds": seconds(processes.grace),
        });
    }
    json
}

#[test]
fn shared_license_files() {
    for (name, mut vector) in vectors::<LicenseFileVector>("license-files") {
        let algorithm = match vector.algorithm.as_str() {
            "encrypted" => LicenseFileAlgorithm::Encrypted,
            "plain" => LicenseFileAlgorithm::Plain,
            other => panic!("The test does not know the algorithm {other} of {name}."),
        };
        let fingerprint = vector.fingerprint;
        let mut request =
            OpenLicenseFileRequest::new(vector.license_file, vector.license_key, algorithm).device(
                move || match &fingerprint {
                    Some(fingerprint) => Ok(Device::new(fingerprint)),
                    None => Err(Error::fingerprint_unavailable(
                        "the test has no fingerprint",
                    )),
                },
            );
        for (key_id, public_key) in vector.signing_keys {
            request = request.signing_key(key_id, public_key);
        }

        let result = open_license_file(request);

        let is_expected = match (vector.expected.error.as_deref(), &result) {
            (None, Ok(contents)) => {
                // The worked examples have no field `trial`, and the SDK must read it as `false`.
                let license = vector.expected.contents["license"].as_object_mut().unwrap();
                license.entry("trial").or_insert(json!(false));
                assert_eq!(contents_json(contents), vector.expected.contents, "{name}");
                true
            }
            (Some("invalidLicenseFile"), Err(Error::InvalidLicenseFile))
            | (Some("invalidSigningKey"), Err(Error::InvalidSigningKey { .. }))
            | (Some("fingerprintUnavailable"), Err(Error::FingerprintUnavailable(_))) => true,
            _ => false,
        };
        assert!(is_expected, "{name}: {result:?}");
    }
}

#[tokio::test]
async fn recorded_check_outs() {
    for (file, algorithm, is_trial) in [
        ("check-out-200-plain", LicenseFileAlgorithm::Plain, false),
        (
            "check-out-200-encrypted",
            LicenseFileAlgorithm::Encrypted,
            false,
        ),
        ("check-out-200-trial", LicenseFileAlgorithm::Plain, true),
    ] {
        let (client, vector) = recorded(file);
        let license_key = recorded_key(&vector.request.body);
        let check_out = client
            .check_out(LicenseRequest::new(license_key))
            .await
            .unwrap();
        assert!(check_out.valid && check_out.reason.is_none(), "{file}");

        let fingerprint = vector.request.body["device"]["fingerprint"].as_str();
        let contents = open_license_file(
            OpenLicenseFileRequest::new(check_out.license_file.unwrap(), license_key, algorithm)
                .signing_key(&vector.request.signing_key_id, &vector.signing_public_key)
                .device(Device::new(fingerprint.unwrap())),
        )
        .unwrap();

        assert_eq!(contents.license.trial, is_trial, "{file}");
        assert!(contents.meta.scope.is_some(), "{file}");
        assert_eq!(Some(contents.meta.issued_at), check_out.issued_at, "{file}");
        assert_eq!(
            Some(contents.meta.expires_at),
            check_out.expires_at,
            "{file}"
        );
        assert_eq!(Some(contents.meta.ttl), check_out.ttl, "{file}");
        let check = contents.check_at(check_out.signed_at, None).unwrap();
        assert!(check.valid, "{file}");
    }

    for (file, reason) in [
        ("check-out-200-not-claimed", LicenseReason::NotClaimed),
        (
            "check-out-200-offline-validation-not-enabled",
            LicenseReason::OfflineValidationNotEnabled,
        ),
    ] {
        let (client, vector) = recorded(file);
        let request = LicenseRequest::new(recorded_key(&vector.request.body));
        let check_out = client.check_out(request).await.unwrap();

        assert!(!check_out.valid, "{file}");
        assert_eq!(check_out.reason, Some(reason), "{file}");
        assert_eq!(check_out.license_file, None, "{file}");
    }
}

async fn recorded_update(
    file: &str,
    version: &str,
    product_id: &str,
) -> (DistributionClient, Result<UpdateCheck, Error>) {
    let RecordedVector {
        request,
        signing_public_key,
        response,
    } = recorded_vector(file);
    let mut update_request = UpdateRequest::new(version)
        .platform(Platform::Darwin)
        .arch(Architecture::Arm64);
    update_request.license_key.clone_from(&request.license_key);

    let (key_id, nonce) = (request.signing_key_id.clone(), request.nonce.clone());
    let server = TestServer::new(move |sent| {
        assert_eq!(sent.method().as_str(), request.method);
        assert_eq!(sent.uri().to_string(), request.url);
        assert_eq!(
            sent.headers()
                .get("seatify-license-key")
                .map(|key| key.to_str().unwrap()),
            request.license_key.as_deref()
        );
        assert!(!sent.headers().contains_key("seatify-publishable-key"));

        let mut answer = Response::new(response.body.clone().into_bytes());
        *answer.status_mut() = response.status.try_into()?;
        *answer.headers_mut() = response.header_map();
        Ok(answer)
    });
    let mut client = DistributionClient::builder(product_id)
        .signing_key(key_id, signing_public_key)
        .base_url("https://dist.seatify.test")
        .transport(server)
        .build()
        .unwrap();
    client.api.new_nonce = Box::new(move || Ok(nonce.clone()));

    let result = client.check_for_update(update_request).await;
    (client, result)
}

#[tokio::test]
async fn recorded_update_checks() {
    const PRODUCT_ID: &str = "y7gpv08uebd0aqsn";

    let (client, check) = recorded_update("update-200", "1.0.0+build.7", PRODUCT_ID).await;
    let check = check.unwrap();
    assert!(check.valid);
    assert_eq!(check.current, "1.0.0+build.7");
    let update = check.update.unwrap();
    assert_eq!(
        (update.version.as_str(), update.artifacts.len()),
        ("1.2.0", 3)
    );
    let artifact = update.artifact.unwrap();
    assert_eq!(artifact.arch, Some(Architecture::Universal));

    let file = vectors_folder().join("recorded/update-200-artifact.bin");
    client.verify(&artifact, &file).await.unwrap();
    let other = client.verify(&update.artifacts[1], &file).await;
    assert!(matches!(other, Err(Error::InvalidArtifact)), "{other:?}");

    let (_, check) = recorded_update("update-200-no-update", "99.0.0", PRODUCT_ID).await;
    let check = check.unwrap();
    assert!(check.valid && check.reason.is_none() && check.update.is_none());

    let (_, check) = recorded_update("update-200-product-mismatch", "1.0.0", PRODUCT_ID).await;
    let check = check.unwrap();
    assert!(!check.valid && check.update.is_none());
    assert_eq!(check.reason, Some(LicenseReason::ProductMismatch));

    let (_, check) = recorded_update("update-401", "1.0.0", PRODUCT_ID).await;
    assert!(matches!(check, Err(Error::InvalidLicenseKey)), "{check:?}");

    let (_, check) = recorded_update("update-404", "1.0.0", "zzzzzzzzzzzzzzzz").await;
    assert!(matches!(check, Err(Error::ProductNotFound)), "{check:?}");
}
