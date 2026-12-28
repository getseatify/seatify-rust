use std::{
    env::consts::ARCH,
    fmt,
    fs::File,
    io::{self, Read},
    path::Path,
    sync::Arc,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use http::{HeaderMap, HeaderValue, StatusCode};
use ring::digest::{Context, SHA256};
use serde::Deserialize;
use url::Url;

use crate::{
    Architecture, Artifact, Device, Error, LicenseReason, Platform, ReleaseChannel, Transport,
    Update, UpdateCheck, UpdateRequest,
    api_client::{ApiClient, ApiClientOptions, Verified},
    system::PLATFORM,
};

const DEFAULT_BASE_URL: &str = "https://dist.seatify.dev";
const MAX_FINGERPRINT_LENGTH: usize = 1024;

#[derive(Deserialize)]
struct UpdateCheckAnswer {
    valid: bool,
    reason: Option<LicenseReason>,
    current: String,
    update: Option<Update>,
}

/// Sends requests to the Distribution API. It verifies the signature of every answer before it reads the
/// answer.
///
/// ```no_run
/// # async fn check(downloaded_file: &str) -> Result<(), seatify::Error> {
/// use seatify::{DistributionClient, UpdateRequest};
///
/// let client = DistributionClient::builder("<product id>")
///     .signing_key("<key id>", "<public key in Base64>")
///     .build()?;
///
/// let request = UpdateRequest::new(env!("CARGO_PKG_VERSION")).license_key("<license key>");
/// let check = client.check_for_update(request).await?;
/// if let Some(artifact) = check.update.and_then(|update| update.artifact) {
///     // Download the file from `artifact.url` first.
///     client.verify(&artifact, downloaded_file).await?;
/// }
/// # Ok(())
/// # }
/// ```
pub struct DistributionClient {
    pub(crate) api: ApiClient,
    product_id: String,
}

impl DistributionClient {
    /// Starts the configuration of a client with the ID of the product.
    pub fn builder(product_id: impl Into<String>) -> DistributionClientBuilder {
        DistributionClientBuilder {
            product_id: product_id.into(),
            options: ApiClientOptions::new(DEFAULT_BASE_URL, |status| match status {
                StatusCode::UNAUTHORIZED => Some(Error::InvalidLicenseKey),
                StatusCode::NOT_FOUND => Some(Error::ProductNotFound),
                _ => None,
            }),
        }
    }

    /// Asks which release the application should install instead of the version that it runs.
    ///
    /// The check offers the newest release with a higher version that has a file for the platform and the
    /// architecture. It never offers a lower version. The check does not claim the license.
    ///
    /// Decide on `valid` of the answer. A refused license is not an error.
    ///
    /// # Errors
    ///
    /// The call returns [`Error::InvalidLicenseKey`] when the license key is missing or not known,
    /// [`Error::ProductNotFound`] when no product has the product ID of the client, and the errors of a
    /// request.
    pub async fn check_for_update(&self, request: UpdateRequest) -> Result<UpdateCheck, Error> {
        let headers = license_headers(
            request.license_key.as_deref().unwrap_or_default(),
            request.device.as_ref(),
        )?;
        let url = self.update_url(request);
        let Verified { answer, signed_at } =
            self.api.get::<UpdateCheckAnswer>(url, headers).await?;

        Ok(UpdateCheck {
            valid: answer.valid,
            reason: answer.reason,
            current: answer.current,
            update: answer.update,
            signed_at,
        })
    }

    /// Checks that a downloaded file is the file of the artifact and that Seatify signed it. Call it before the
    /// application installs the file.
    ///
    /// The method compares the SHA-256 of the file with the `sha256` of the artifact. Then it checks the
    /// `signature` of the artifact with the embedded key that `signing_key_id` names. The method reads the whole
    /// file, so it can take a few seconds for a large file. It reads the file on a thread for blocking work.
    ///
    /// # Errors
    ///
    /// The method returns [`Error::InvalidArtifact`] when the file fails a check. Delete the file, and do not
    /// install it. The method returns [`Error::UnreadableFile`] when the file cannot be read.
    pub async fn verify(&self, artifact: &Artifact, path: impl AsRef<Path>) -> Result<(), Error> {
        let path = path.as_ref().to_owned();
        let sha256 = tokio::task::spawn_blocking(move || file_sha256(&path))
            .await
            .map_err(io::Error::from)
            .flatten()
            .map_err(|error| Error::UnreadableFile(Arc::new(error)))?;

        let signature = STANDARD
            .decode(&artifact.signature)
            .map_err(|_| Error::InvalidArtifact)?;
        let is_signed = self.api.verifier.signing_keys.verify(
            &artifact.signing_key_id,
            format!("artifact/{sha256}").as_bytes(),
            &signature,
        );
        if sha256 != artifact.sha256 || !is_signed {
            return Err(Error::InvalidArtifact);
        }

        Ok(())
    }

    // The type of `query_pairs_mut` cannot move between threads, so an async method cannot use it.
    fn update_url(&self, request: UpdateRequest) -> Url {
        let (platform, arch) = if request.any_platform {
            (None, None)
        } else {
            let build_platform = || Platform::from(PLATFORM.to_owned());
            (
                Some(request.platform.unwrap_or_else(build_platform)),
                Some(request.arch.unwrap_or_else(build_architecture)),
            )
        };

        let mut url = self.api.url("/v1/products");
        url.path_segments_mut()
            .expect("An HTTP address has a path.")
            .push(&self.product_id)
            .push("update");

        // The signatures of the recorded test answers cover this order.
        url.query_pairs_mut()
            .append_pair("version", &request.version)
            .extend_pairs(
                [
                    (
                        "channel",
                        request.channel.as_ref().map(ReleaseChannel::as_str),
                    ),
                    ("constraint", request.constraint.as_deref()),
                    ("platform", platform.as_ref().map(Platform::as_str)),
                    ("arch", arch.as_ref().map(Architecture::as_str)),
                    ("filetype", request.filetype.as_deref()),
                ]
                .into_iter()
                .filter_map(|(name, value)| Some((name, value.filter(|value| !value.is_empty())?))),
            );
        url
    }
}

impl fmt::Debug for DistributionClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DistributionClient")
            .field("product_id", &self.product_id)
            .finish_non_exhaustive()
    }
}

pub(crate) fn license_headers(
    license_key: &str,
    device: Option<&Device>,
) -> Result<HeaderMap, Error> {
    let mut headers = HeaderMap::new();
    let license_key = license_key.trim().to_uppercase();
    if license_key.is_empty() {
        return Ok(headers);
    }

    let mut license_key =
        HeaderValue::from_str(&license_key).map_err(|_| Error::InvalidLicenseKey)?;
    license_key.set_sensitive(true);
    headers.insert("seatify-license-key", license_key);

    // A header cannot carry every fingerprint that the License API accepts. The fingerprint is only for the
    // activity of the license, so it must never make an update check fail.
    let fingerprint = device.map_or("", |device| device.fingerprint.trim());
    let can_be_sent = !fingerprint.is_empty()
        && fingerprint.len() <= MAX_FINGERPRINT_LENGTH
        && fingerprint.bytes().all(|byte| matches!(byte, b' '..=b'~'));
    if can_be_sent && let Ok(fingerprint) = HeaderValue::from_str(fingerprint) {
        headers.insert("seatify-device-fingerprint", fingerprint);
    }

    Ok(headers)
}

fn build_architecture() -> Architecture {
    match ARCH {
        "x86_64" => Architecture::Amd64,
        "aarch64" => Architecture::Arm64,
        other => Architecture::from(other.to_owned()),
    }
}

fn file_sha256(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut context = Context::new(&SHA256);
    let mut buffer = vec![0; 128 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(length) => context.update(&buffer[..length]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }

    Ok(context
        .finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Configures a [`DistributionClient`].
#[must_use]
pub struct DistributionClientBuilder {
    product_id: String,
    options: ApiClientOptions,
}

impl DistributionClientBuilder {
    /// Sets the embedded key that Seatify signs the answers with. The public key is an Ed25519 key in
    /// Base64. A client needs this key.
    pub fn signing_key(mut self, key_id: impl Into<String>, public_key: impl Into<String>) -> Self {
        let key_id = key_id.into();
        self.options.signing_key_id.clone_from(&key_id);
        self.older_signing_key(key_id, public_key)
    }

    /// Adds an embedded key from before a rotation. A file keeps the signature of the key that was active when
    /// its upload finished.
    pub fn older_signing_key(
        mut self,
        key_id: impl Into<String>,
        public_key: impl Into<String>,
    ) -> Self {
        self.options
            .signing_keys
            .insert(key_id.into(), public_key.into());
        self
    }

    /// Changes the address of the Distribution API. The default is `https://dist.seatify.dev`.
    pub fn base_url(mut self, base_url: impl Into<String>) -> Self {
        self.options.base_url = base_url.into();
        self
    }

    /// Changes the time after which a request fails. The default is 60 seconds.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.options.timeout = timeout;
        self
    }

    /// Sets the largest difference between the signed date of an answer and the clock of the device. The
    /// client does not check the date by default. The signature of each answer covers the new nonce of its
    /// request, so an old answer cannot be used again.
    pub fn max_clock_skew(mut self, max_clock_skew: Duration) -> Self {
        self.options.max_clock_skew = Some(max_clock_skew);
        self
    }

    /// Replaces the [`HttpTransport`] that sends the requests.
    ///
    /// [`HttpTransport`]: crate::HttpTransport
    pub fn transport(mut self, transport: impl Transport + 'static) -> Self {
        self.options.transport = Arc::new(transport);
        self
    }

    /// Creates the client. It sends no request.
    ///
    /// # Errors
    ///
    /// The call returns [`Error::InvalidSigningKey`] when a signing key is missing or not valid, and
    /// [`Error::InvalidBaseUrl`] when the address is not valid.
    pub fn build(self) -> Result<DistributionClient, Error> {
        Ok(DistributionClient {
            api: ApiClient::new(self.options)?,
            product_id: self.product_id,
        })
    }
}

impl fmt::Debug for DistributionClientBuilder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DistributionClientBuilder")
            .field("product_id", &self.product_id)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
