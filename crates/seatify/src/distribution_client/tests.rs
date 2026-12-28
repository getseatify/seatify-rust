use std::{fs, path::PathBuf};

use http::Response;
use ring::{digest::digest, signature::Ed25519KeyPair};
use serde_json::{Value, json};
use time::macros::datetime;

use super::*;
use crate::{
    Device,
    test_server::{
        Signing, TEST_KEY_ID, TEST_NONCE, TestServer, encoded_public_key, test_key, test_now,
    },
};

const PRODUCT_ID: &str = "y7gpv08uebd0aqsn";
const OLDER_KEY_ID: &str = "olderkey00000001";

fn no_update() -> Value {
    json!({ "valid": true, "reason": null, "current": "1.4.0", "update": null })
}

fn artifact_json() -> Value {
    json!({
        "id": "art0000000000001",
        "filename": "BEACON-1.4.0.zip",
        "filetype": "zip",
        "platform": "darwin",
        "arch": "universal",
        "content_type": "application/zip",
        "size": 5_000_000_000_u64,
        "sha256": "abab",
        "signature": "c2lnbmF0dXJl",
        "signing_key_id": "key0000000000001",
        "vendor_signature": "dmVuZG9y",
        "url": "https://dist.seatify.test/v1/products/p/releases/1.4.0/artifacts/BEACON-1.4.0.zip",
    })
}

fn with_update() -> Value {
    let mut unknown = artifact_json();
    unknown["filetype"] = Value::Null;
    unknown["platform"] = json!("haiku");
    unknown["arch"] = json!("riscv64");
    unknown["vendor_signature"] = Value::Null;

    json!({
        "valid": true,
        "reason": null,
        "current": "1.1.0",
        "update": {
            "id": "rel0000000000001",
            "version": "1.4.0",
            "channel": "stable",
            "name": null,
            "notes": "Updates through Sparkle.",
            "published_at": "2026-09-21T23:00:00Z",
            "artifacts": [artifact_json(), unknown],
            "artifact": artifact_json(),
        },
    })
}

fn server(answer: &Value) -> TestServer {
    // The answers of the tests live as long as the test program.
    let body: &'static str = answer.to_string().leak();
    TestServer::new(move |request| {
        Ok(Signing {
            target: request
                .uri()
                .path_and_query()
                .unwrap()
                .as_str()
                .to_owned()
                .leak(),
            host: "dist.seatify.test".to_owned(),
            body,
            ..Signing::ping()
        }
        .sign())
    })
}

fn client(server: &TestServer) -> DistributionClient {
    let mut client = DistributionClient::builder(PRODUCT_ID)
        .signing_key(TEST_KEY_ID, encoded_public_key(&test_key(1)))
        .older_signing_key(OLDER_KEY_ID, encoded_public_key(&test_key(2)))
        .base_url("https://dist.seatify.test")
        .transport(server.clone())
        .build()
        .unwrap();
    client.api.new_nonce = Box::new(|| Ok(TEST_NONCE.to_owned()));
    client
}

async fn check(answer: &Value) -> Result<UpdateCheck, Error> {
    client(&server(answer))
        .check_for_update(UpdateRequest::new("1.1.0"))
        .await
}

async fn sent(request: UpdateRequest) -> http::Request<Vec<u8>> {
    let server = server(&no_update());
    client(&server).check_for_update(request).await.unwrap();
    server.requests.lock().unwrap().remove(0)
}

#[tokio::test]
async fn a_check_sends_the_version_the_build_and_the_key() {
    let request = sent(UpdateRequest::new("1.4.0").license_key(" atlas-key\n")).await;

    assert_eq!(request.method(), "GET");
    assert_eq!(
        request.uri().to_string(),
        format!(
            "https://dist.seatify.test/v1/products/{PRODUCT_ID}/update?version=1.4.0&platform={PLATFORM}&arch={}",
            build_architecture()
        )
    );
    assert!(request.body().is_empty());
    let headers = request.headers();
    assert_eq!(headers["seatify-license-key"], "ATLAS-KEY");
    assert!(headers["seatify-license-key"].is_sensitive());
    assert_eq!(headers["seatify-signing-key"], TEST_KEY_ID);
    assert!(!headers.contains_key("seatify-publishable-key"));
    assert!(!headers.contains_key("seatify-device-fingerprint"));
}

#[test]
fn the_architecture_of_the_build_has_the_name_of_the_api() {
    assert!(matches!(
        build_architecture(),
        Architecture::Amd64 | Architecture::Arm64 | Architecture::X86 | Architecture::Arm
    ));
}

#[tokio::test]
async fn the_query_has_the_chosen_filters() {
    for (request, expected) in [
        (
            UpdateRequest::new("1.4.0")
                .channel(ReleaseChannel::Beta)
                .constraint("1")
                .platform(Platform::Windows)
                .arch(Architecture::Arm64)
                .filetype("tar.gz"),
            "version=1.4.0&channel=beta&constraint=1&platform=windows&arch=arm64&filetype=tar.gz",
        ),
        (
            UpdateRequest::new("1.4.0")
                .platform(Platform::Windows)
                .any_platform(),
            "version=1.4.0",
        ),
        (
            UpdateRequest::new("1.4.0")
                .constraint("")
                .filetype("")
                .any_platform(),
            "version=1.4.0",
        ),
        (
            UpdateRequest::new("2.1.0-beta.1+42")
                .constraint("2&channel=dev")
                .any_platform(),
            "version=2.1.0-beta.1%2B42&constraint=2%26channel%3Ddev",
        ),
    ] {
        assert_eq!(sent(request).await.uri().query(), Some(expected));
    }
}

#[tokio::test]
async fn a_product_id_cannot_change_the_path() {
    let server = server(&no_update());
    let mut client = client(&server);
    client.product_id = "a/b?c%2F".to_owned();
    client
        .check_for_update(UpdateRequest::new("1.4.0").any_platform())
        .await
        .unwrap();

    assert_eq!(
        server.requests.lock().unwrap()[0].uri().path(),
        "/v1/products/a%2Fb%3Fc%252F/update"
    );
}

#[tokio::test]
async fn only_a_fingerprint_that_a_header_can_carry_is_sent() {
    let longest = "x".repeat(1024);
    let too_long = "x".repeat(1025);
    for (fingerprint, expected) in [
        ("test-fingerprint", Some("test-fingerprint")),
        (" custom fingerprint\r\n", Some("custom fingerprint")),
        (&longest, Some(longest.as_str())),
        (&too_long, None),
        ("", None),
        (" \n", None),
        ("a\nb", None),
        ("a\r\nSeatify-Nonce: b", None),
        ("a\tb", None),
        ("a\0b", None),
        ("a\x7fb", None),
        ("gerät-1", None),
        ("設備", None),
    ] {
        let device = Device::new(fingerprint).hostname("test-mac");
        let request = UpdateRequest::new("1.4.0")
            .license_key("ATLAS-KEY")
            .device(device);
        let request = sent(request).await;

        let header = request.headers().get("seatify-device-fingerprint");
        assert_eq!(
            header.map(|value| value.to_str().unwrap()),
            expected,
            "{fingerprint:?}"
        );
        assert!(!request.headers().values().any(|value| value == "test-mac"));
    }
}

#[tokio::test]
async fn no_fingerprint_is_sent_without_a_license_key() {
    for license_key in [None, Some(""), Some(" \n")] {
        let mut request = UpdateRequest::new("1.4.0").device(Device::new("test-fingerprint"));
        request.license_key = license_key.map(str::to_owned);
        let request = sent(request).await;

        assert!(!request.headers().contains_key("seatify-license-key"));
        assert!(!request.headers().contains_key("seatify-device-fingerprint"));
    }
}

#[tokio::test]
async fn a_license_key_that_a_header_cannot_carry_is_not_sent() {
    for license_key in ["ATLAS\nKEY", "ATLAS–KEY"] {
        let server = server(&no_update());
        let result = client(&server)
            .check_for_update(UpdateRequest::new("1.4.0").license_key(license_key))
            .await;

        assert!(
            matches!(result, Err(Error::InvalidLicenseKey)),
            "{result:?}"
        );
        assert!(server.requests.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_signature_over_another_query_is_refused() {
    let server = TestServer::new(|_| {
        Ok(Signing {
            target: "/v1/products/y7gpv08uebd0aqsn/update?version=9.9.9",
            host: "dist.seatify.test".to_owned(),
            body: r#"{"valid":true,"reason":null,"current":"1.4.0","update":null}"#,
            ..Signing::ping()
        }
        .sign())
    });
    let result = client(&server)
        .check_for_update(UpdateRequest::new("1.4.0").any_platform())
        .await;

    assert!(matches!(result, Err(Error::InvalidSignature)), "{result:?}");
}

#[tokio::test]
async fn an_update_has_every_value() {
    let artifact = Artifact {
        id: "art0000000000001".into(),
        filename: "BEACON-1.4.0.zip".into(),
        filetype: Some("zip".into()),
        platform: Some(Platform::Darwin),
        arch: Some(Architecture::Universal),
        content_type: "application/zip".into(),
        size: 5_000_000_000,
        sha256: "abab".into(),
        signature: "c2lnbmF0dXJl".into(),
        signing_key_id: "key0000000000001".into(),
        vendor_signature: Some("dmVuZG9y".into()),
        url: "https://dist.seatify.test/v1/products/p/releases/1.4.0/artifacts/BEACON-1.4.0.zip"
            .into(),
    };
    let unknown = Artifact {
        filetype: None,
        platform: Some(Platform::Unknown("haiku".into())),
        arch: Some(Architecture::Unknown("riscv64".into())),
        vendor_signature: None,
        ..artifact.clone()
    };
    let expected = UpdateCheck {
        valid: true,
        reason: None,
        current: "1.1.0".into(),
        update: Some(Update {
            id: "rel0000000000001".into(),
            version: "1.4.0".into(),
            channel: ReleaseChannel::Stable,
            name: None,
            notes: Some("Updates through Sparkle.".into()),
            published_at: datetime!(2026-09-21 23:00 UTC),
            artifacts: vec![artifact.clone(), unknown],
            artifact: Some(artifact),
        }),
        signed_at: test_now(),
    };

    assert_eq!(check(&with_update()).await.unwrap(), expected);
}

#[tokio::test]
async fn an_unknown_channel_is_kept_and_no_file_can_match() {
    let mut answer = with_update();
    answer["update"]["channel"] = json!("nightly");
    answer["update"]["artifact"] = Value::Null;
    let update = check(&answer).await.unwrap().update.unwrap();

    assert_eq!(update.channel.as_str(), "nightly");
    assert_eq!(update.artifact, None);
}

#[tokio::test]
async fn a_refused_license_is_a_result() {
    let answer =
        json!({ "valid": false, "reason": "suspended", "current": "1.4.0", "update": null });
    let check = check(&answer).await.unwrap();

    assert!(!check.valid);
    assert_eq!(check.reason, Some(LicenseReason::Suspended));
    assert_eq!(check.update, None);
}

#[tokio::test]
async fn an_answer_without_a_required_field_is_unreadable() {
    let mut answers = vec![json!({}), json!([])];
    for pointer in [
        "/valid",
        "/current",
        "/update/version",
        "/update/published_at",
        "/update/artifacts",
        "/update/artifacts/0/sha256",
        "/update/artifact/url",
    ] {
        let mut answer = with_update();
        let (parent, field) = pointer.rsplit_once('/').unwrap();
        let parent = answer.pointer_mut(parent).unwrap().as_object_mut().unwrap();
        parent.remove(field).unwrap();
        answers.push(answer);
    }

    for answer in answers {
        let result = check(&answer).await;
        assert!(
            matches!(result, Err(Error::UnreadableAnswer)),
            "{answer}: {result:?}"
        );
    }
}

async fn refused(status: u16, body: &'static str) -> Error {
    let server = TestServer::new(move |_| {
        Ok(Response::builder()
            .status(status)
            .header("retry-after", "12")
            .body(body.into())?)
    });
    client(&server)
        .check_for_update(UpdateRequest::new("1.1.0"))
        .await
        .unwrap_err()
}

#[tokio::test]
async fn a_status_has_the_error_of_the_distribution_api() {
    let error = refused(401, r#"{"message":"A license key is required."}"#).await;
    assert!(matches!(error, Error::InvalidLicenseKey), "{error:?}");

    let error = refused(404, r#"{"message":"The product was not found."}"#).await;
    assert!(matches!(error, Error::ProductNotFound), "{error:?}");

    let body = r#"{"message":"The submitted details are not valid.","errors":{"channel":"The channel is not valid."}}"#;
    let error = refused(400, body).await;
    assert!(
        matches!(&error, Error::InvalidRequest { fields, .. } if fields["channel"] == "The channel is not valid."),
        "{error:?}"
    );

    let error = refused(429, "").await;
    assert!(
        matches!(error, Error::RateLimited { retry_after: Some(wait) } if wait.as_secs() == 12),
        "{error:?}"
    );

    let error = refused(500, "<html></html>").await;
    assert!(
        matches!(error, Error::UnexpectedStatus { status: 500, .. }),
        "{error:?}"
    );
}

#[tokio::test]
async fn the_builder_needs_a_key_and_has_a_default_address() {
    let result = DistributionClient::builder(PRODUCT_ID).build();
    assert!(
        matches!(result, Err(Error::InvalidSigningKey { .. })),
        "{result:?}"
    );

    let server = TestServer::new(|_| Err("the test has no network".into()));
    let client = DistributionClient::builder(PRODUCT_ID)
        .signing_key(TEST_KEY_ID, encoded_public_key(&test_key(1)))
        .transport(server.clone())
        .build()
        .unwrap();
    client
        .check_for_update(UpdateRequest::new("1.4.0"))
        .await
        .unwrap_err();

    assert_eq!(
        server.requests.lock().unwrap()[0].uri().host(),
        Some("dist.seatify.dev")
    );
}

struct TestFile(PathBuf);

impl TestFile {
    fn new(name: &str, content: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!("seatify-{}-{name}", std::process::id()));
        fs::write(&path, content).unwrap();
        Self(path)
    }
}

impl Drop for TestFile {
    fn drop(&mut self) {
        fs::remove_file(&self.0).unwrap();
    }
}

fn hash_of(content: &[u8]) -> String {
    let hash = digest(&SHA256, content);
    hash.as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn sign(text: &str, key: &Ed25519KeyPair) -> String {
    STANDARD.encode(key.sign(text.as_bytes()))
}

fn artifact(content: &[u8], key: &Ed25519KeyPair, key_id: &str) -> Artifact {
    let mut artifact: Artifact = serde_json::from_value(artifact_json()).unwrap();
    artifact.sha256 = hash_of(content);
    artifact.signature = sign(&format!("artifact/{}", artifact.sha256), key);
    artifact.signing_key_id = key_id.to_owned();
    artifact
}

// The content is larger than one part that the SDK reads.
fn large_content() -> Vec<u8> {
    b"Seatify".repeat(100_000)
}

#[tokio::test]
async fn a_file_of_the_release_is_valid() {
    let client = client(&server(&no_update()));
    for content in [Vec::new(), b"small".to_vec(), large_content()] {
        let file = TestFile::new("valid", &content);
        for (seed, key_id) in [(1, TEST_KEY_ID), (2, OLDER_KEY_ID)] {
            let artifact = artifact(&content, &test_key(seed), key_id);
            client.verify(&artifact, &file.0).await.unwrap();
        }
    }
}

#[tokio::test]
async fn a_file_that_fails_a_check_is_refused() {
    let client = client(&server(&no_update()));
    let key = test_key(1);
    let content = large_content();
    let mut changed = content.clone();
    changed[500_000] ^= 1;
    let shortened = &content[..content.len() - 1];

    let valid = artifact(&content, &key, TEST_KEY_ID);
    let with_hash = |sha256: String| Artifact {
        sha256,
        ..valid.clone()
    };
    let with_signature = |signature: String| Artifact {
        signature,
        ..valid.clone()
    };
    let upper_case = valid.sha256.to_uppercase();

    for (case, artifact, content) in [
        ("a changed file", valid.clone(), changed.as_slice()),
        ("a shortened file", valid.clone(), shortened),
        (
            "a changed file with its own hash",
            with_hash(hash_of(&changed)),
            &changed,
        ),
        (
            "the hash of another file",
            with_hash(hash_of(&changed)),
            &content,
        ),
        (
            "an upper-case hash",
            with_hash(upper_case.clone()),
            &content,
        ),
        (
            "another key",
            artifact(&content, &test_key(2), TEST_KEY_ID),
            &content,
        ),
        (
            "an unknown key ID",
            artifact(&content, &key, "unknown"),
            &content,
        ),
        (
            "a signature over the upper-case hash",
            with_signature(sign(&format!("artifact/{upper_case}"), &key)),
            &content,
        ),
        (
            "a signature without the prefix",
            with_signature(sign(&valid.sha256, &key)),
            &content,
        ),
        (
            "a signature that is not Base64",
            with_signature("not Base64".into()),
            &content,
        ),
        ("no signature", with_signature(String::new()), &content),
    ] {
        let file = TestFile::new("refused", content);
        let result = client.verify(&artifact, &file.0).await;
        assert!(
            matches!(result, Err(Error::InvalidArtifact)),
            "{case}: {result:?}"
        );
    }
}

#[tokio::test]
async fn a_file_that_cannot_be_read_keeps_its_error() {
    let artifact = artifact(b"small", &test_key(1), TEST_KEY_ID);
    let result = client(&server(&no_update()))
        .verify(&artifact, "a-missing-folder/a-missing-file")
        .await;

    assert!(
        matches!(&result, Err(Error::UnreadableFile(cause)) if cause.kind() == io::ErrorKind::NotFound),
        "{result:?}"
    );
}

#[test]
fn a_client_and_its_calls_can_move_between_threads() {
    fn check<T: Send>(value: T) -> T {
        value
    }
    let client = check(client(&server(&no_update())));
    let artifact = artifact(b"small", &test_key(1), TEST_KEY_ID);

    drop(check(client.check_for_update(UpdateRequest::new("1.4.0"))));
    drop(check(client.verify(&artifact, "file")));
}
