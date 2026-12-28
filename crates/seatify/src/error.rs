use std::{collections::BTreeMap, sync::Arc, time::Duration};

use time::OffsetDateTime;

use crate::LicenseReason;

/// Every error of the SDK.
///
/// The text of an error is written for developers, such as for a log. Show the users of the application
/// your own message for each error.
#[derive(Clone, Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// An embedded signing key is not a Base64 Ed25519 public key, or the builder got no signing key. The
    /// key ID is empty when the key is missing.
    #[error("the embedded signing key {key_id:?} is not valid")]
    InvalidSigningKey {
        /// The ID of the key.
        key_id: String,
    },

    /// The builder of the license manager got an empty product ID.
    #[error("the product ID is missing")]
    MissingProductId,

    /// An interval of the license manager is zero.
    #[error("an interval of the license manager is zero")]
    InvalidInterval,

    /// The base URL is not an HTTP address.
    #[error("the base URL {base_url:?} is not valid")]
    InvalidBaseUrl {
        /// The address that the builder got.
        base_url: String,
    },

    /// The API answered with the status 400.
    #[error("the request is not valid: {message} {fields:?}")]
    InvalidRequest {
        /// The message of the API.
        message: String,

        /// The message of each field that is not valid. A field of a nested object has a path, such as
        /// `device.fingerprint`. The map is empty when no field is wrong, such as when the signing key is
        /// not known.
        fields: BTreeMap<String, String>,
    },

    /// The License API answered with the status 401. The publishable key is missing, deleted or not valid.
    #[error("the publishable key is not valid")]
    InvalidPublishableKey,

    /// The Distribution API answered with the status 401. The license key is missing or not known.
    #[error("the license key is missing or not valid")]
    InvalidLicenseKey,

    /// The Distribution API answered with the status 404. No product has the product ID of the client.
    #[error("the product was not found")]
    ProductNotFound,

    /// The API answered with the status 429. The application sent too many requests.
    #[error("there are too many requests")]
    RateLimited {
        /// The time to wait, when the answer names it.
        retry_after: Option<Duration>,
    },

    /// The API answered with a status that the client does not expect, such as 500.
    #[error("the API answered with the unexpected status {status}: {message}")]
    UnexpectedStatus {
        /// The status of the answer.
        status: u16,

        /// The message of the API.
        message: String,
    },

    /// The answer has no valid signature. Something changed the answer on the way, or no embedded key has
    /// the key ID of the signature. Handle the answer as if the API could not be reached.
    #[error("the answer has no valid signature")]
    InvalidSignature,

    /// The signed date of the answer is too far from the clock of the device. A client returns this error
    /// only when the application sets a largest difference.
    #[error(
        "the clock of this device is not correct, because the answer was signed at {signed_at}"
    )]
    ClockMismatch {
        /// The signed date of the answer.
        signed_at: OffsetDateTime,
    },

    /// The signature is valid, but the body is not the JSON that the client expects.
    #[error("the answer cannot be read")]
    UnreadableAnswer,

    /// The request did not reach the API, or the answer did not arrive. The source of the error has the
    /// cause.
    #[error("the API cannot be reached")]
    Network(#[source] Arc<dyn std::error::Error + Send + Sync>),

    /// The fingerprint of the device cannot be read, such as in a container without a machine ID. Set your
    /// own [`Device`] in this case. The source of the error has the cause.
    ///
    /// [`Device`]: crate::Device
    #[error("the fingerprint of this device cannot be read")]
    FingerprintUnavailable(#[source] Arc<dyn std::error::Error + Send + Sync>),

    /// The license file is changed, or it is for another license or another device. Delete the stored file,
    /// and check out a new one.
    #[error("the license file is not valid")]
    InvalidLicenseFile,

    /// The lifetime of the license file has ended. This is not the expiry of the license. Validate the
    /// license, and check out a new file.
    #[error("the license file expired at {expires_at}")]
    LicenseFileExpired {
        /// The time when the file expired.
        expires_at: OffsetDateTime,
    },

    /// The clock of the device is earlier than a time that the application has already seen.
    #[error("the clock of this device is earlier than {latest_seen_at}, which was already seen")]
    ClockMovedBack {
        /// The latest time that is known. It is the issue time of the license file when the file is newer
        /// than the time that the application passed.
        latest_seen_at: OffsetDateTime,
    },

    /// The downloaded file is not the file of the release. Delete the file, and do not install it.
    #[error("the downloaded file is not valid")]
    InvalidArtifact,

    /// The downloaded file cannot be read. The source of the error has the cause.
    #[error("the downloaded file cannot be read")]
    UnreadableFile(#[source] Arc<std::io::Error>),

    /// The stored license cannot be read, written or deleted. The source of the error has the cause.
    #[error("the stored license is not available")]
    StorageUnavailable(#[source] Arc<dyn std::error::Error + Send + Sync>),

    /// The API refused an activation, a trial start or a release of the license manager.
    #[error("the license was refused: {reason}")]
    LicenseRefused {
        /// The cause of the refusal.
        reason: LicenseReason,
    },

    /// The license manager already stores a license.
    #[error("the license manager already stores a license")]
    LicenseAlreadyStored,
}

impl Error {
    pub(crate) fn network(cause: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        Self::Network(Arc::from(cause.into()))
    }

    pub(crate) fn fingerprint_unavailable(
        cause: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Self {
        Self::FingerprintUnavailable(Arc::from(cause.into()))
    }
}
