use std::error::Error as _;

use seatify::{Error, LicenseReason};
use serde::Serialize;

/// An error of the license manager in a window.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowError {
    code: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<LicenseReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_after_ms: Option<u64>,
}

impl From<&Error> for WindowError {
    fn from(error: &Error) -> Self {
        // A window cannot read the source of an error, so the message has every cause.
        let mut message = error.to_string();
        let mut source = error.source();
        while let Some(cause) = source {
            message += &format!(": {cause}");
            source = cause.source();
        }

        Self {
            code: code(error),
            message,
            reason: match error {
                Error::LicenseRefused { reason } => Some(reason.clone()),
                _ => None,
            },
            // The API sends whole seconds. JavaScript cannot represent every number of 64 bits.
            retry_after_ms: match error {
                Error::RateLimited { retry_after } => {
                    let seconds = retry_after.unwrap_or_default().as_secs();
                    Some(seconds.min(u32::MAX.into()) * 1000)
                }
                _ => None,
            },
        }
    }
}

impl From<Error> for WindowError {
    fn from(error: Error) -> Self {
        (&error).into()
    }
}

// The codes are the codes of the JavaScript SDK.
fn code(error: &Error) -> &'static str {
    match error {
        Error::InvalidSigningKey { .. } => "invalidSigningKey",
        Error::InvalidRequest { .. } => "invalidRequest",
        Error::InvalidPublishableKey => "invalidPublishableKey",
        Error::InvalidLicenseKey => "invalidLicenseKey",
        Error::ProductNotFound => "productNotFound",
        Error::RateLimited { .. } => "rateLimited",
        Error::UnexpectedStatus { .. } => "unexpectedStatus",
        Error::InvalidSignature => "invalidSignature",
        Error::ClockMismatch { .. } => "clockMismatch",
        Error::UnreadableAnswer => "unreadableAnswer",
        Error::Network(_) => "network",
        Error::FingerprintUnavailable(_) => "fingerprintUnavailable",
        Error::InvalidLicenseFile => "invalidLicenseFile",
        Error::LicenseFileExpired { .. } => "licenseFileExpired",
        Error::ClockMovedBack { .. } => "clockMovedBack",
        Error::InvalidArtifact => "invalidArtifact",
        Error::StorageUnavailable(_) => "storageUnavailable",
        Error::LicenseRefused { .. } => "licenseRefused",
        Error::LicenseAlreadyStored => "licenseAlreadyStored",
        // The other errors belong to the configuration, and the app does not start with them.
        _ => "unknown",
    }
}
