use std::{collections::BTreeMap, error::Error as _, io, time::Duration};

use http::{HeaderMap, Response};

use super::*;
use crate::{
    TransportFuture,
    test_server::{
        Signing, TEST_KEY_ID, TEST_NONCE, TestServer, encoded_public_key, set_header, test_key,
        test_now, with_test_nonce,
    },
};

type Change<T> = (&'static str, fn(&mut T));

fn answering(change: impl Fn(&mut Signing<'static>) + Send + Sync + 'static) -> TestServer {
    TestServer::new(move |_| {
        let mut signing = Signing::ping();
        change(&mut signing);
        Ok(signing.sign())
    })
}

fn answering_status(
    status: u16,
    body: &'static str,
    retry_after: Option<&'static str>,
) -> TestServer {
    TestServer::new(move |_| {
        let mut response = Response::builder().status(status);
        if let Some(seconds) = retry_after {
            response = response.header("retry-after", seconds);
        }
        Ok(response.body(body.into())?)
    })
}

#[tokio::test]
async fn ping_sends_the_keys_and_a_nonce() {
    let server = answering(|_| {});
    server.client().ping().await.unwrap();

    {
        let requests = server.requests.lock().unwrap();
        assert_eq!(requests[0].method(), "GET");
        assert_eq!(requests[0].uri(), "https://license.seatify.test/v1/ping");
    }
    assert_eq!(server.header(0, "seatify-publishable-key"), "sfy_pk_test");
    assert_eq!(server.header(0, "seatify-signing-key"), TEST_KEY_ID);
    assert_eq!(server.header(0, "seatify-nonce"), TEST_NONCE);
    assert_eq!(
        server.header(0, "user-agent"),
        concat!("seatify-rust/", env!("CARGO_PKG_VERSION"))
    );
}

#[tokio::test]
async fn each_request_has_a_new_nonce() {
    let server = TestServer::new(|request| {
        let nonce = request.headers()["seatify-nonce"].to_str()?.to_owned();
        Ok(Signing {
            nonce,
            ..Signing::ping()
        }
        .sign())
    });
    let client = server.builder().build().unwrap();

    client.ping().await.unwrap();
    client.ping().await.unwrap();

    assert_eq!(server.header(0, "seatify-nonce").len(), 22);
    assert_ne!(
        server.header(0, "seatify-nonce"),
        server.header(1, "seatify-nonce")
    );
}

#[tokio::test]
async fn ping_returns_the_product_and_the_signed_date() {
    let ping = answering(|_| {}).client().ping().await.unwrap();

    assert_eq!(ping.product.id, "y7gpv08uebd0aqsn");
    assert_eq!(ping.product.name, "Atlas Server");
    assert_eq!(ping.product.code, "ATLAS");
    assert_eq!(ping.signed_at, test_now());
}

#[tokio::test]
async fn a_changed_signing_is_refused() {
    let changes: [Change<Signing>; 9] = [
        ("another nonce", |s| s.nonce = "other-nonce".into()),
        ("no nonce", |s| s.nonce = String::new()),
        ("another path", |s| s.target = "/v1/licenses/validate"),
        ("another method", |s| s.method = "post"),
        ("another host", |s| s.host = "license.seatify.dev".into()),
        ("an unknown key ID", |s| s.key_id = "otherkey00000001"),
        ("another key with the same key ID", |s| s.key = test_key(2)),
        ("another algorithm", |s| s.algorithm = "rsa-sha256"),
        ("other signed headers", |s| {
            s.headers = "(request-target) host date digest"
        }),
    ];

    for (name, change) in changes {
        let result = answering(change).client().ping().await;
        assert!(
            matches!(result, Err(Error::InvalidSignature)),
            "{name}: {result:?}"
        );
    }
}

#[tokio::test]
async fn a_changed_answer_is_refused() {
    let changes: [Change<Response<Vec<u8>>>; 8] = [
        ("a changed body", |a| *a.body_mut() = b"{}".to_vec()),
        ("no digest", |a| drop(a.headers_mut().remove("digest"))),
        ("no signature", |a| {
            drop(a.headers_mut().remove("seatify-signature"))
        }),
        ("no date", |a| drop(a.headers_mut().remove("date"))),
        ("a date that is not an HTTP date", |a| {
            set_header(a.headers_mut(), "date", "2027-01-15T08:00:00Z")
        }),
        ("a changed date", |a| {
            set_header(a.headers_mut(), "date", "Fri, 15 Jan 2027 08:00:01 GMT")
        }),
        ("a parameter without quotes", |a| {
            change_signature(
                a.headers_mut(),
                r#"algorithm="ed25519""#,
                "algorithm=ed25519",
            );
        }),
        ("a signature that is not Base64", |a| {
            change_signature(
                a.headers_mut(),
                r#" signature=""#,
                r#" signature="not base64 "#,
            );
        }),
    ];

    for (name, change) in changes {
        let server = TestServer::new(move |_| {
            let mut answer = Signing::ping().sign();
            change(&mut answer);
            Ok(answer)
        });
        let result = server.client().ping().await;
        assert!(
            matches!(result, Err(Error::InvalidSignature)),
            "{name}: {result:?}"
        );
    }
}

fn change_signature(headers: &mut HeaderMap, from: &str, to: &str) {
    let signature = headers["seatify-signature"]
        .to_str()
        .unwrap()
        .replace(from, to);
    set_header(headers, "seatify-signature", &signature);
}

#[tokio::test]
async fn other_spaces_in_the_signature_header_are_accepted() {
    for separator in [",", " , ", ",  ", ",\t"] {
        let server = TestServer::new(move |_| {
            let mut answer = Signing::ping().sign();
            change_signature(answer.headers_mut(), "\", ", &format!("\"{separator}"));
            Ok(answer)
        });
        server.client().ping().await.unwrap();
    }
}

#[tokio::test]
async fn an_older_key_still_verifies() {
    let server = answering(|signing| {
        signing.key = test_key(2);
        signing.key_id = "oldkey0000000001";
    });
    let client = server
        .builder()
        .older_signing_key("oldkey0000000001", encoded_public_key(&test_key(2)))
        .build()
        .unwrap();

    with_test_nonce(client).ping().await.unwrap();
    assert_eq!(server.header(0, "seatify-signing-key"), TEST_KEY_ID);
}

#[tokio::test]
async fn the_signed_date_is_compared_with_the_clock_only_on_request() {
    let five_minutes = Some(Duration::from_secs(300));
    let cases = [
        (five_minutes, -301, true),
        (five_minutes, 301, true),
        (five_minutes, -300, false),
        (five_minutes, 300, false),
        (None, -365 * 24 * 3600, false),
    ];

    for (max_clock_skew, offset, refused) in cases {
        let date = test_now() + time::Duration::seconds(offset);
        let mut builder = answering(move |signing| signing.date = date).builder();
        if let Some(limit) = max_clock_skew {
            builder = builder.max_clock_skew(limit);
        }

        match with_test_nonce(builder.build().unwrap()).ping().await {
            Ok(ping) => assert!(!refused && ping.signed_at == date, "{offset}"),
            Err(Error::ClockMismatch { signed_at }) => {
                assert!(refused && signed_at == date, "{offset}")
            }
            Err(error) => panic!("The offset {offset} gives the error {error:?}."),
        }
    }
}

#[tokio::test]
async fn a_signed_body_that_is_not_the_expected_json_is_unreadable() {
    for body in [
        "{}",
        "[]",
        "pong",
        "",
        r#"{"product":{"id":"x","name":"x"}}"#,
    ] {
        let result = answering(move |signing| signing.body = body)
            .client()
            .ping()
            .await;
        assert!(
            matches!(result, Err(Error::UnreadableAnswer)),
            "{body}: {result:?}"
        );
    }
}

#[tokio::test]
async fn a_bad_request_has_the_message_and_the_fields() {
    let body = r#"{"message":"The submitted details are not valid.","errors":{"device.fingerprint":"A fingerprint is required."}}"#;
    let Err(Error::InvalidRequest { message, fields }) =
        answering_status(400, body, None).client().ping().await
    else {
        panic!("The error is not InvalidRequest.");
    };

    assert_eq!(message, "The submitted details are not valid.");
    let expected = (
        "device.fingerprint".to_owned(),
        "A fingerprint is required.".to_owned(),
    );
    assert_eq!(fields, BTreeMap::from([expected]));
}

#[tokio::test]
async fn an_unauthorized_request_has_an_invalid_publishable_key() {
    let result = answering_status(401, "{}", None).client().ping().await;
    assert!(
        matches!(result, Err(Error::InvalidPublishableKey)),
        "{result:?}"
    );
}

#[tokio::test]
async fn too_many_requests_have_the_time_to_wait() {
    let cases = [
        (Some("30"), Some(30)),
        (Some("99999999999"), Some(99_999_999_999)),
        (Some("99999999999999999999999"), Some(u64::MAX)),
        (Some("Fri, 15 Jan 2027 08:00:00 GMT"), None),
        (Some("-5"), None),
        (Some(""), None),
        (None, None),
    ];

    for (header, seconds) in cases {
        let result = answering_status(429, "{}", header).client().ping().await;
        let Err(Error::RateLimited { retry_after }) = result else {
            panic!("The header {header:?} gives {result:?}.");
        };
        assert_eq!(retry_after, seconds.map(Duration::from_secs), "{header:?}");
    }
}

#[tokio::test]
async fn an_unexpected_status_has_the_message_of_the_answer_or_of_the_status() {
    let cases = [
        (
            500,
            r#"{"message":"The server failed."}"#,
            "The server failed.",
        ),
        (502, "<html>Bad Gateway</html>", "Bad Gateway"),
    ];

    for (sent_status, body, expected) in cases {
        let result = answering_status(sent_status, body, None)
            .client()
            .ping()
            .await;
        assert!(
            matches!(&result, Err(Error::UnexpectedStatus { status, message }) if *status == sent_status && message == expected),
            "{result:?}"
        );
    }
}

#[tokio::test]
async fn a_network_error_keeps_its_cause() {
    let server = TestServer::new(|_| Err(io::Error::other("no route to host").into()));
    let error = server.client().ping().await.unwrap_err();

    assert!(matches!(error, Error::Network(_)));
    assert_eq!(error.source().unwrap().to_string(), "no route to host");
}

struct SilentTransport;

impl Transport for SilentTransport {
    fn send(&self, _: http::Request<Vec<u8>>) -> TransportFuture<'_> {
        Box::pin(std::future::pending())
    }
}

#[tokio::test(start_paused = true)]
async fn a_request_without_an_answer_ends_after_the_timeout() {
    let client = answering(|_| {})
        .builder()
        .transport(SilentTransport)
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    let start = tokio::time::Instant::now();

    let result = client.ping().await;

    assert!(matches!(result, Err(Error::Network(_))), "{result:?}");
    assert_eq!(start.elapsed().as_secs(), 15);
}

#[test]
fn a_signing_key_that_is_not_valid_is_refused() {
    let valid = encoded_public_key(&test_key(1));
    let builder = || LicenseClient::builder("sfy_pk_test");
    let cases = [
        (builder(), ""),
        (builder().older_signing_key("older", &valid), ""),
        (builder().signing_key("bad", "not base64"), "bad"),
        (builder().signing_key("short", "AAAA"), "short"),
        (builder().signing_key("line\nfeed", &valid), "line\nfeed"),
        (
            builder()
                .signing_key("good", &valid)
                .older_signing_key("older", "AAAA"),
            "older",
        ),
    ];

    for (builder, expected) in cases {
        let result = builder.build();
        assert!(
            matches!(&result, Err(Error::InvalidSigningKey { key_id }) if key_id == expected),
            "{expected}: {result:?}"
        );
    }
}

#[test]
fn a_base_url_that_is_not_valid_is_refused() {
    for address in [
        "license.seatify.test",
        "https://",
        "https://a b",
        "ftp://license.seatify.test",
    ] {
        let result = answering(|_| {}).builder().base_url(address).build();
        assert!(
            matches!(&result, Err(Error::InvalidBaseUrl { base_url }) if base_url == address),
            "{address}: {result:?}"
        );
    }
}

#[test]
fn a_publishable_key_that_a_header_cannot_have_is_refused() {
    let result = LicenseClient::builder("sfy_pk\n")
        .signing_key(TEST_KEY_ID, encoded_public_key(&test_key(1)))
        .build();
    assert!(
        matches!(result, Err(Error::InvalidPublishableKey)),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_base_url_with_a_path_keeps_the_path() {
    let server = answering(|signing| signing.target = "/seatify/v1/ping");
    let client = server
        .builder()
        .base_url("https://license.seatify.test/seatify/")
        .build()
        .unwrap();

    with_test_nonce(client).ping().await.unwrap();
}

#[test]
fn the_debug_output_does_not_show_the_publishable_key() {
    let server = answering(|_| {});
    assert!(!format!("{:?}{:?}", server.builder(), server.client()).contains("sfy_pk_test"));
}

#[test]
fn a_client_and_its_errors_can_move_between_threads() {
    fn check<T: Send + Sync + 'static>() {}
    check::<LicenseClient>();
    check::<Error>();
}
