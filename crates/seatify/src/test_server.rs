use std::sync::{Arc, Mutex};

use base64::{Engine, engine::general_purpose::STANDARD};
use http::{HeaderMap, HeaderValue, Request, Response};
use ring::{
    digest::{SHA256, digest},
    signature::{Ed25519KeyPair, KeyPair},
};
use time::{Duration, OffsetDateTime, macros::format_description};

use crate::{
    Device, LicenseClient, LicenseClientBuilder, Transport, TransportError, TransportFuture,
};

pub(crate) const TEST_KEY_ID: &str = "testkey000000001";
pub(crate) const TEST_NONCE: &str = "test-nonce";
pub(crate) const PING_BODY: &str = r#"{"message":"pong","api":"license","product":{"id":"y7gpv08uebd0aqsn","name":"Atlas Server","code":"ATLAS"}}"#;

pub(crate) fn test_now() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + Duration::seconds(1_800_000_000)
}

pub(crate) fn test_key(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
}

pub(crate) fn encoded_public_key(key: &Ed25519KeyPair) -> String {
    STANDARD.encode(key.public_key())
}

/// The parts of a signed answer. A test changes one part to get an answer that the SDK must refuse.
pub(crate) struct Signing<'a> {
    pub(crate) key: Ed25519KeyPair,
    pub(crate) key_id: &'static str,
    pub(crate) algorithm: &'static str,
    pub(crate) headers: &'static str,
    pub(crate) method: &'a str,
    pub(crate) target: &'a str,
    pub(crate) host: String,
    pub(crate) date: OffsetDateTime,
    pub(crate) nonce: String,
    pub(crate) body: &'a str,
}

impl Signing<'_> {
    pub(crate) fn ping() -> Self {
        Self {
            key: test_key(1),
            key_id: TEST_KEY_ID,
            algorithm: "ed25519",
            headers: "(request-target) host date digest seatify-nonce",
            method: "get",
            target: "/v1/ping",
            host: "license.seatify.test".to_owned(),
            date: test_now(),
            nonce: TEST_NONCE.to_owned(),
            body: PING_BODY,
        }
    }

    pub(crate) fn sign(self) -> Response<Vec<u8>> {
        let Self {
            key,
            key_id,
            algorithm,
            headers,
            method,
            target,
            host,
            date,
            nonce,
            body,
        } = self;
        let http_date = format_description!(
            "[weekday repr:short], [day] [month repr:short] [year] [hour]:[minute]:[second] GMT"
        );
        let date = date.format(&http_date).unwrap();
        let digest = format!(
            "sha-256={}",
            STANDARD.encode(digest(&SHA256, body.as_bytes()))
        );
        let signing_string = format!(
            "(request-target): {method} {target}\nhost: {host}\ndate: {date}\ndigest: {digest}\nseatify-nonce: {nonce}"
        );
        let signature = STANDARD.encode(key.sign(signing_string.as_bytes()));

        Response::builder()
            .header("date", date)
            .header("digest", digest)
            .header("seatify-nonce", nonce)
            .header(
                "seatify-signature",
                format!(r#"keyid="{key_id}", algorithm="{algorithm}", signature="{signature}", headers="{headers}""#),
            )
            .body(body.as_bytes().to_vec())
            .unwrap()
    }
}

type Answer = dyn Fn(&Request<Vec<u8>>) -> Result<Response<Vec<u8>>, TransportError> + Send + Sync;

#[derive(Clone)]
pub(crate) struct TestServer {
    answer: Arc<Answer>,
    pub(crate) requests: Arc<Mutex<Vec<Request<Vec<u8>>>>>,
}

impl TestServer {
    pub(crate) fn new(
        answer: impl Fn(&Request<Vec<u8>>) -> Result<Response<Vec<u8>>, TransportError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            answer: Arc::new(answer),
            requests: Arc::default(),
        }
    }

    pub(crate) fn header(&self, request: usize, name: &str) -> String {
        self.requests.lock().unwrap()[request].headers()[name]
            .to_str()
            .unwrap()
            .to_owned()
    }

    pub(crate) fn body(&self, request: usize) -> serde_json::Value {
        serde_json::from_slice(self.requests.lock().unwrap()[request].body()).unwrap()
    }

    pub(crate) fn builder(&self) -> LicenseClientBuilder {
        LicenseClient::builder("sfy_pk_test")
            .signing_key(TEST_KEY_ID, encoded_public_key(&test_key(1)))
            .base_url("https://license.seatify.test")
            .device(Device::new("test-fingerprint").hostname("test-mac"))
            .omit_platform()
            .transport(self.clone())
    }

    pub(crate) fn client(&self) -> LicenseClient {
        with_test_nonce(self.builder().build().unwrap())
    }
}

impl Transport for TestServer {
    fn send(&self, request: Request<Vec<u8>>) -> TransportFuture<'_> {
        let answer = (self.answer)(&request);
        self.requests.lock().unwrap().push(request);
        Box::pin(async { answer })
    }
}

pub(crate) fn with_test_nonce(mut client: LicenseClient) -> LicenseClient {
    client.api.new_nonce = Box::new(|| Ok(TEST_NONCE.to_owned()));
    client.api.now = test_now;
    client
}

pub(crate) fn set_header(headers: &mut HeaderMap, name: &'static str, value: &str) {
    headers.insert(name, HeaderValue::from_str(value).unwrap());
}
