use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::Duration,
};

use http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode, header};
use serde::{Serialize, de::DeserializeOwned};
use time::OffsetDateTime;
use url::Url;

use crate::{
    Error, HttpTransport, Transport,
    random::random_text,
    response_verifier::{ResponseVerifier, SentRequest},
    signing_keys::SigningKeys,
};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
const USER_AGENT: &str = concat!("seatify-rust/", env!("CARGO_PKG_VERSION"));

pub(crate) struct ApiClientOptions {
    pub(crate) base_url: String,
    pub(crate) signing_key_id: String,
    pub(crate) signing_keys: HashMap<String, String>,
    pub(crate) timeout: Duration,
    pub(crate) max_clock_skew: Option<Duration>,
    pub(crate) transport: Arc<dyn Transport>,
    pub(crate) user_agent: &'static str,
    // The status 401 has another meaning in each API.
    pub(crate) refusal: fn(StatusCode) -> Option<Error>,
}

impl ApiClientOptions {
    pub(crate) fn new(base_url: &str, refusal: fn(StatusCode) -> Option<Error>) -> Self {
        Self {
            base_url: base_url.to_owned(),
            signing_key_id: String::new(),
            signing_keys: HashMap::new(),
            timeout: DEFAULT_TIMEOUT,
            max_clock_skew: None,
            transport: Arc::new(HttpTransport::new()),
            user_agent: USER_AGENT,
            refusal,
        }
    }
}

pub(crate) struct Verified<T> {
    pub(crate) answer: T,
    pub(crate) signed_at: OffsetDateTime,
}

pub(crate) struct ApiClient {
    base_url: Url,
    signing_key_id: HeaderValue,
    pub(crate) verifier: ResponseVerifier,
    timeout: Duration,
    transport: Arc<dyn Transport>,
    user_agent: &'static str,
    refusal: fn(StatusCode) -> Option<Error>,
    pub(crate) new_nonce: Box<dyn Fn() -> Result<String, Error> + Send + Sync>,
    pub(crate) now: fn() -> OffsetDateTime,
}

impl ApiClient {
    pub(crate) fn new(options: ApiClientOptions) -> Result<Self, Error> {
        let ApiClientOptions {
            base_url,
            signing_key_id,
            signing_keys,
            ..
        } = options;

        let Ok(signing_key_header) = HeaderValue::from_str(&signing_key_id) else {
            return Err(Error::InvalidSigningKey {
                key_id: signing_key_id,
            });
        };
        if !signing_keys.contains_key(&signing_key_id) {
            return Err(Error::InvalidSigningKey {
                key_id: signing_key_id,
            });
        }

        let base_url = match Url::parse(&base_url) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => url,
            _ => return Err(Error::InvalidBaseUrl { base_url }),
        };

        Ok(Self {
            base_url,
            signing_key_id: signing_key_header,
            verifier: ResponseVerifier {
                signing_keys: SigningKeys::new(signing_keys)?,
                max_clock_skew: options.max_clock_skew,
            },
            timeout: options.timeout,
            transport: options.transport,
            user_agent: options.user_agent,
            refusal: options.refusal,
            new_nonce: Box::new(|| random_text().map_err(Error::network)),
            now: OffsetDateTime::now_utc,
        })
    }

    pub(crate) fn url(&self, path: &str) -> Url {
        let mut url = self.base_url.clone();
        url.set_path(&format!(
            "{}{path}",
            self.base_url.path().trim_end_matches('/')
        ));
        url
    }

    pub(crate) async fn get<T: DeserializeOwned>(
        &self,
        url: Url,
        headers: HeaderMap,
    ) -> Result<Verified<T>, Error> {
        self.send(Method::GET, url, headers, Vec::new()).await
    }

    pub(crate) async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        mut headers: HeaderMap,
        body: &impl Serialize,
    ) -> Result<Verified<T>, Error> {
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        let body = serde_json::to_vec(body).expect("The body has only text.");

        self.send(Method::POST, self.url(path), headers, body).await
    }

    async fn send<T: DeserializeOwned>(
        &self,
        method: Method,
        url: Url,
        mut headers: HeaderMap,
        body: Vec<u8>,
    ) -> Result<Verified<T>, Error> {
        let nonce = (self.new_nonce)()?;

        headers.insert("seatify-signing-key", self.signing_key_id.clone());
        headers.insert(
            "seatify-nonce",
            HeaderValue::from_str(&nonce).map_err(Error::network)?,
        );
        headers.insert(
            header::USER_AGENT,
            HeaderValue::from_static(self.user_agent),
        );

        let mut request = Request::new(body);
        *request.method_mut() = method.clone();
        *request.uri_mut() = url.as_str().parse().map_err(Error::network)?;
        *request.headers_mut() = headers;

        let response = tokio::time::timeout(self.timeout, self.transport.send(request))
            .await
            .map_err(Error::network)?
            .map_err(Error::network)?;
        if response.status() != StatusCode::OK {
            return Err((self.refusal)(response.status()).unwrap_or_else(|| refusal(&response)));
        }

        let sent = SentRequest {
            method: &method,
            url: &url,
            nonce: &nonce,
        };
        let signed_at =
            self.verifier
                .verify(&sent, response.headers(), response.body(), (self.now)())?;
        let answer =
            serde_json::from_slice(response.body()).map_err(|_| Error::UnreadableAnswer)?;

        Ok(Verified { answer, signed_at })
    }
}

fn refusal(response: &Response<Vec<u8>>) -> Error {
    let status = response.status();
    // A proxy can answer with a page that is not JSON.
    let answer: serde_json::Value = serde_json::from_slice(response.body()).unwrap_or_default();
    let message = answer["message"]
        .as_str()
        .or(status.canonical_reason())
        .unwrap_or_default()
        .to_owned();

    match status {
        StatusCode::BAD_REQUEST => Error::InvalidRequest {
            message,
            fields: field_messages(&answer),
        },
        StatusCode::TOO_MANY_REQUESTS => Error::RateLimited {
            retry_after: retry_after(response.headers()),
        },
        _ => Error::UnexpectedStatus {
            status: status.as_u16(),
            message,
        },
    }
}

fn field_messages(answer: &serde_json::Value) -> BTreeMap<String, String> {
    answer["errors"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(field, message)| Some((field.clone(), message.as_str()?.to_owned())))
        .collect()
}

fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let seconds = headers.get(header::RETRY_AFTER)?.to_str().ok()?;
    if seconds.is_empty() || !seconds.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }

    // A number that is too large must not become a short wait.
    Some(Duration::from_secs(seconds.parse().unwrap_or(u64::MAX)))
}
