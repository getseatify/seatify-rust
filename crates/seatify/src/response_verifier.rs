use std::{collections::HashMap, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use http::{HeaderMap, Method};
use ring::digest::{SHA256, digest};
use time::{OffsetDateTime, format_description::well_known::Rfc2822};
use url::{Position, Url};

use crate::{Error, signing_keys::SigningKeys};

const SIGNED_HEADERS: &str = "(request-target) host date digest seatify-nonce";

pub(crate) struct SentRequest<'a> {
    pub(crate) method: &'a Method,
    pub(crate) url: &'a Url,
    pub(crate) nonce: &'a str,
}

pub(crate) struct ResponseVerifier {
    pub(crate) signing_keys: SigningKeys,
    pub(crate) max_clock_skew: Option<Duration>,
}

impl ResponseVerifier {
    // The signing string is built from the request that was sent and from the received bytes. Only the date
    // is taken from the answer.
    pub(crate) fn verify(
        &self,
        request: &SentRequest<'_>,
        headers: &HeaderMap,
        body: &[u8],
        now: OffsetDateTime,
    ) -> Result<OffsetDateTime, Error> {
        let signed_at = self
            .verify_signature(request, headers, body)
            .ok_or(Error::InvalidSignature)?;

        match self.max_clock_skew {
            Some(limit) if (signed_at - now).unsigned_abs() > limit => {
                Err(Error::ClockMismatch { signed_at })
            }
            _ => Ok(signed_at),
        }
    }

    fn verify_signature(
        &self,
        request: &SentRequest<'_>,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Option<OffsetDateTime> {
        let header = |name| headers.get(name)?.to_str().ok();

        let digest = format!("sha-256={}", STANDARD.encode(digest(&SHA256, body)));
        if header("digest")? != digest {
            return None;
        }

        let parameters = signature_parameters(header("seatify-signature")?)?;
        if *parameters.get("algorithm")? != "ed25519"
            || *parameters.get("headers")? != SIGNED_HEADERS
        {
            return None;
        }
        let signature = STANDARD.decode(parameters.get("signature")?).ok()?;

        let date = header("date")?;
        let signed_at = OffsetDateTime::parse(date, &Rfc2822).ok()?;

        let SentRequest { method, url, nonce } = request;
        let method = method.as_str().to_ascii_lowercase();
        let target = &url[Position::BeforePath..Position::AfterQuery];
        let host = &url[Position::BeforeHost..Position::AfterPort];
        let signing_string = format!(
            "(request-target): {method} {target}\nhost: {host}\ndate: {date}\ndigest: {digest}\nseatify-nonce: {nonce}"
        );

        self.signing_keys
            .verify(
                parameters.get("keyid")?,
                signing_string.as_bytes(),
                &signature,
            )
            .then_some(signed_at)
    }
}

fn signature_parameters(header: &str) -> Option<HashMap<&str, &str>> {
    header
        .split(',')
        .map(|parameter| {
            let (name, value) = parameter.trim().split_once('=')?;
            Some((name, value.strip_prefix('"')?.strip_suffix('"')?))
        })
        .collect()
}
