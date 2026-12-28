use std::{
    fmt,
    sync::{Arc, OnceLock},
    time::Duration,
};

use http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use serde::{Deserialize, de::DeserializeOwned};
use time::{OffsetDateTime, serde::rfc3339};

use crate::{
    ClaimRequest, Device, DeviceSource, Error, LicenseCheck, LicenseCheckOut, LicenseReason,
    LicenseRelease, LicenseRequest, Ping, ProcessExit, ProcessRequest, StartTrialRequest,
    Transport, TrialStart,
    api_client::{ApiClient, ApiClientOptions, Verified},
    details::{AppDetails, DetailOptions, Details},
    device::SystemDevice,
    license_check::{LicenseCheckAnswer, seconds},
    license_requests::{DeviceBody, ProcessBody, RequestBody},
    ping::PingAnswer,
};

const DEFAULT_BASE_URL: &str = "https://license.seatify.dev";

#[derive(Deserialize)]
struct ReleaseAnswer {
    released: bool,
    reason: Option<LicenseReason>,
}

#[derive(Deserialize)]
struct ExitAnswer {
    exited: bool,
    reason: Option<LicenseReason>,
}

#[derive(Deserialize)]
struct CheckOutAnswer {
    valid: bool,
    reason: Option<LicenseReason>,
    certificate: Option<String>,
    #[serde(default, with = "rfc3339::option")]
    issued: Option<OffsetDateTime>,
    #[serde(default, with = "rfc3339::option")]
    expires_at: Option<OffsetDateTime>,
    #[serde(default, deserialize_with = "seconds")]
    ttl: Option<Duration>,
}

#[derive(Deserialize)]
struct TrialStartAnswer {
    #[serde(flatten)]
    check: LicenseCheckAnswer,
    key: Option<String>,
}

/// Sends requests to the License API. It verifies the signature of every answer before it reads the answer.
///
/// The client sends the details about the application and the device with a claim, a validation, a heartbeat,
/// a check-out and a trial start. The dashboard shows the details, and they never change the answer. A detail
/// that cannot be read is not sent.
pub struct LicenseClient {
    pub(crate) api: ApiClient,
    publishable_key: HeaderValue,
    pub(crate) device: Arc<dyn DeviceSource>,
    detail_options: DetailOptions,
    app_version: Option<String>,
    app_build: Option<String>,
    pub(crate) details: OnceLock<Details>,
}

impl LicenseClient {
    /// Starts the configuration of a client with the publishable key of the product.
    pub fn builder(publishable_key: impl Into<String>) -> LicenseClientBuilder {
        LicenseClientBuilder {
            publishable_key: publishable_key.into(),
            options: ApiClientOptions::new(DEFAULT_BASE_URL, |status| {
                (status == StatusCode::UNAUTHORIZED).then_some(Error::InvalidPublishableKey)
            }),
            device: None,
            include_hostname: false,
            detail_options: DetailOptions::default(),
            app_version: None,
            app_build: None,
        }
    }

    /// Checks that the publishable key is valid and that the License API can be reached.
    ///
    /// # Errors
    ///
    /// The call returns [`Error::InvalidPublishableKey`] when no product has the key.
    pub async fn ping(&self) -> Result<Ping, Error> {
        let Verified {
            answer: PingAnswer { product },
            signed_at,
        } = self
            .api
            .get(self.api.url("/v1/ping"), self.headers())
            .await?;

        Ok(Ping { product, signed_at })
    }

    /// Claims the license for the user and the device.
    ///
    /// The policy of the license decides what the claim binds. A claim can take a seat for the user, bind the
    /// device, or both. The License API ignores a user or a device that the policy does not bind, so the
    /// application can send both in every claim.
    ///
    /// Decide on `valid` of the answer. A refused claim is not an error.
    ///
    /// # Errors
    ///
    /// The call returns [`Error::FingerprintUnavailable`] when the device cannot be identified, and the errors
    /// of a request.
    pub async fn claim(&self, request: ClaimRequest) -> Result<LicenseCheck, Error> {
        let mut body = self.detailed_body(Some(&request.license_key), request.device)?;
        body.user = request.user;

        self.license_check("/v1/licenses/claim", &body).await
    }

    /// Checks that the license can be used on the device.
    ///
    /// Validate the license on each start. When the policy binds devices, the device must claim the license
    /// first. A validation does not start the heartbeat lease again.
    ///
    /// Decide on `valid` of the answer. A refused validation is not an error.
    ///
    /// # Errors
    ///
    /// The call returns the same errors as [`claim`](Self::claim).
    pub async fn validate(&self, request: LicenseRequest) -> Result<LicenseCheck, Error> {
        let body = self.detailed_body(Some(&request.license_key), request.device)?;

        self.license_check("/v1/licenses/validate", &body).await
    }

    /// Starts the heartbeat lease of the device again.
    ///
    /// Send a heartbeat every `heartbeat.interval` of the [`LicenseCheck`] while the application runs. When the
    /// lease ends, Seatify releases the device, and the heartbeat answers [`LicenseReason::NotClaimed`]. The
    /// application must then claim the license again.
    ///
    /// The answer never has entitlements. A refused heartbeat is not an error.
    ///
    /// # Errors
    ///
    /// The call returns the same errors as [`claim`](Self::claim).
    pub async fn heartbeat(&self, request: LicenseRequest) -> Result<LicenseCheck, Error> {
        let body = self.detailed_body(Some(&request.license_key), request.device)?;

        self.license_check("/v1/licenses/heartbeat", &body).await
    }

    /// Removes the binding of the device from the license. The device slot is then free for another device.
    ///
    /// Release the license when the user signs out or moves the license to another device. The release also
    /// works on an expired or suspended license. The seat of the user stays. The release of a trial license
    /// answers [`LicenseReason::ReleaseNotAllowed`]. A refused release is not an error.
    ///
    /// # Errors
    ///
    /// The call returns the same errors as [`claim`](Self::claim).
    pub async fn release(&self, request: LicenseRequest) -> Result<LicenseRelease, Error> {
        let body = self.body(Some(&request.license_key), request.device)?;
        let Verified {
            answer: ReleaseAnswer { released, reason },
            signed_at,
        } = self.post("/v1/licenses/release", &body).await?;

        Ok(LicenseRelease {
            released,
            reason,
            signed_at,
        })
    }

    /// Returns a signed license file. The application can check the license from the file when the License API
    /// cannot be reached.
    ///
    /// Check out a new file after each successful validation. The policy of the license must allow offline
    /// validation. When the policy binds devices, the device must claim the license first, and the file is valid
    /// on this device only. Seatify signs the file with the signing key of the client.
    ///
    /// Decide on `valid` of the answer. A refused check-out is not an error.
    ///
    /// # Errors
    ///
    /// The call returns the same errors as [`claim`](Self::claim).
    pub async fn check_out(&self, request: LicenseRequest) -> Result<LicenseCheckOut, Error> {
        let body = self.detailed_body(Some(&request.license_key), request.device)?;
        let Verified { answer, signed_at } = self
            .post::<CheckOutAnswer>("/v1/licenses/check-out", &body)
            .await?;

        let check_out = LicenseCheckOut {
            valid: answer.valid,
            reason: answer.reason,
            license_file: answer.certificate,
            issued_at: answer.issued,
            expires_at: answer.expires_at,
            ttl: answer.ttl,
            signed_at,
        };
        let is_complete = check_out.license_file.is_some()
            && check_out.issued_at.is_some()
            && check_out.expires_at.is_some()
            && check_out.ttl.is_some();
        if check_out.valid && !is_complete {
            return Err(Error::UnreadableAnswer);
        }

        Ok(check_out)
    }

    /// Starts a trial of the product on the device, or returns the trial that the device already started.
    ///
    /// The product needs a trial, which the vendor sets up in the Seatify dashboard. Seatify creates a trial
    /// license, claims the license for the device and answers with the license key. Each device gets one trial of
    /// the product. A second start on the same device returns the same license key and the same expiry date, also
    /// after the application is installed again. Store the license key, and validate it as any other license.
    ///
    /// The start answers [`LicenseReason::TrialNotEnabled`] when the product has no trial or does not allow new
    /// trials, and [`LicenseReason::TrialLimitReached`] when the vendor has reached the trial limit of its plan.
    /// An ended trial answers [`LicenseReason::Expired`]. A refused start is not an error.
    ///
    /// # Errors
    ///
    /// The call returns the same errors as [`claim`](Self::claim).
    pub async fn start_trial(&self, request: StartTrialRequest) -> Result<TrialStart, Error> {
        let mut body = self.detailed_body(None, request.device)?;
        body.user = request.user;
        let Verified {
            answer: TrialStartAnswer { check, key },
            signed_at,
        } = self.post("/v1/licenses/start-trial", &body).await?;

        // An application that stores no key cannot validate the trial later.
        if check.valid && key.is_none() {
            return Err(Error::UnreadableAnswer);
        }

        Ok(TrialStart {
            license_key: key,
            check: check.into_check(signed_at),
        })
    }

    /// Registers this copy of the application on the device and starts the lease of the process.
    ///
    /// Spawn the process each time the application starts, after the device claimed the license. The policy must
    /// count concurrent runs. The claim shows this in `process_heartbeat.tracked`. A spawn with a process ID that
    /// is already running starts its lease again and does not take another process slot.
    ///
    /// The answer has the `process`, and it never has entitlements. The spawn answers
    /// [`LicenseReason::ProcessLimitReached`] when all process slots of the device are taken. A refused spawn is
    /// not an error.
    ///
    /// # Errors
    ///
    /// The call returns the same errors as [`claim`](Self::claim).
    pub async fn spawn_process(&self, request: ProcessRequest) -> Result<LicenseCheck, Error> {
        let body = self.process_body(request)?;

        self.license_check("/v1/processes/spawn", &body).await
    }

    /// Starts the lease of the process again.
    ///
    /// Send a process heartbeat every `process_heartbeat.interval` of the [`LicenseCheck`] while the application
    /// runs. When the lease ends, the process heartbeat answers [`LicenseReason::ProcessNotSpawned`]. The
    /// application must then spawn the process again. A process heartbeat does not start the heartbeat lease of
    /// the device again.
    ///
    /// The answer never has entitlements. A refused process heartbeat is not an error.
    ///
    /// # Errors
    ///
    /// The call returns the same errors as [`claim`](Self::claim).
    pub async fn process_heartbeat(&self, request: ProcessRequest) -> Result<LicenseCheck, Error> {
        let body = self.process_body(request)?;

        self.license_check("/v1/processes/heartbeat", &body).await
    }

    /// Removes the process. The process slot is then free for another copy of the application.
    ///
    /// Report the exit when the application closes. The exit also works on an expired or suspended license. When
    /// the application stops without an exit, the slot is free after the lease of the process ends. A refused exit
    /// is not an error.
    ///
    /// # Errors
    ///
    /// The call returns the same errors as [`claim`](Self::claim).
    pub async fn exit_process(&self, request: ProcessRequest) -> Result<ProcessExit, Error> {
        let body = self.process_body(request)?;
        let Verified {
            answer: ExitAnswer { exited, reason },
            signed_at,
        } = self.post("/v1/processes/exit", &body).await?;

        Ok(ProcessExit {
            exited,
            reason,
            signed_at,
        })
    }

    async fn license_check(
        &self,
        path: &str,
        body: &RequestBody<'_>,
    ) -> Result<LicenseCheck, Error> {
        let Verified { answer, signed_at } = self.post::<LicenseCheckAnswer>(path, body).await?;

        Ok(answer.into_check(signed_at))
    }

    async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &RequestBody<'_>,
    ) -> Result<Verified<T>, Error> {
        self.api.post(path, self.headers(), body).await
    }

    fn headers(&self) -> HeaderMap {
        HeaderMap::from_iter([(
            HeaderName::from_static("seatify-publishable-key"),
            self.publishable_key.clone(),
        )])
    }

    fn body(
        &self,
        license_key: Option<&str>,
        device: Option<Device>,
    ) -> Result<RequestBody<'_>, Error> {
        let device = match device {
            Some(device) => device,
            None => self.device.device()?,
        };

        Ok(RequestBody {
            key: license_key.map(|key| key.trim().to_uppercase()),
            device: DeviceBody {
                fingerprint: device.fingerprint,
                hostname: device.hostname,
                details: None,
            },
            user: None,
            app: None,
            process: None,
        })
    }

    fn detailed_body(
        &self,
        license_key: Option<&str>,
        device: Option<Device>,
    ) -> Result<RequestBody<'_>, Error> {
        let mut body = self.body(license_key, device)?;
        let details = self.details.get_or_init(|| {
            Details::read(
                self.detail_options,
                self.app_version.clone(),
                self.app_build.clone(),
            )
        });
        body.device.details = Some(&details.device);
        body.app = Some(&details.app).filter(|app| **app != AppDetails::default());

        Ok(body)
    }

    fn process_body(&self, request: ProcessRequest) -> Result<RequestBody<'_>, Error> {
        let mut body = self.body(Some(&request.license_key), request.device)?;
        body.process = Some(ProcessBody {
            pid: request.process_id,
        });

        Ok(body)
    }
}

impl fmt::Debug for LicenseClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LicenseClient")
            .finish_non_exhaustive()
    }
}

/// Configures a [`LicenseClient`].
#[must_use]
pub struct LicenseClientBuilder {
    publishable_key: String,
    pub(crate) options: ApiClientOptions,
    device: Option<Arc<dyn DeviceSource>>,
    include_hostname: bool,
    detail_options: DetailOptions,
    pub(crate) app_version: Option<String>,
    app_build: Option<String>,
}

impl LicenseClientBuilder {
    /// Sets the embedded key that Seatify signs the answers with. The public key is an Ed25519 key in
    /// Base64. A client needs this key.
    pub fn signing_key(mut self, key_id: impl Into<String>, public_key: impl Into<String>) -> Self {
        let key_id = key_id.into();
        self.options.signing_key_id.clone_from(&key_id);
        self.older_signing_key(key_id, public_key)
    }

    /// Adds an embedded key from before a rotation. License files and releases keep the signature of the
    /// old key.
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

    /// Changes the address of the License API. The default is `https://license.seatify.dev`.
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

    /// Sets the device that the client sends. The default is the device of [`Device::system`].
    ///
    /// Pass a [`Device`] with your own fingerprint, or a function that returns one.
    pub fn device(mut self, device: impl DeviceSource + 'static) -> Self {
        self.device = Some(Arc::new(device));
        self
    }

    /// Sends the name of the device as the hostname. The name often contains the name of a person, such as
    /// "Anna's MacBook Pro". The client ignores this option when the application sets its own device.
    pub fn include_hostname(mut self) -> Self {
        self.include_hostname = true;
        self
    }

    /// Sets the version of the application, such as "2.4.1". The dashboard counts the devices for each
    /// version. Most applications pass `env!("CARGO_PKG_VERSION")`.
    pub fn app_version(mut self, app_version: impl Into<String>) -> Self {
        self.app_version = Some(app_version.into());
        self
    }

    /// Sets the build of the application, such as "812".
    pub fn app_build(mut self, app_build: impl Into<String>) -> Self {
        self.app_build = Some(app_build.into());
        self
    }

    /// Stops the client from sending the platform, the version of the operating system and the architecture of
    /// the processor.
    pub fn omit_platform(mut self) -> Self {
        self.detail_options.omit_platform = true;
        self
    }

    /// Sends the model of the device, such as "Mac15,3" or "XPS 15 9530".
    pub fn include_model(mut self) -> Self {
        self.detail_options.include_model = true;
        self
    }

    /// Sends the preferred language of the user as a language tag, such as "de-DE".
    pub fn include_locale(mut self) -> Self {
        self.detail_options.include_locale = true;
        self
    }

    /// Creates the client. It sends no request.
    ///
    /// # Errors
    ///
    /// The call returns [`Error::InvalidSigningKey`] when a signing key is missing or not valid,
    /// [`Error::InvalidBaseUrl`] when the address is not valid, and [`Error::InvalidPublishableKey`] when
    /// the publishable key has characters that a request cannot send.
    pub fn build(self) -> Result<LicenseClient, Error> {
        let mut publishable_key = HeaderValue::from_str(&self.publishable_key)
            .map_err(|_| Error::InvalidPublishableKey)?;
        publishable_key.set_sensitive(true);

        Ok(LicenseClient {
            api: ApiClient::new(self.options)?,
            publishable_key,
            device: self.device.unwrap_or_else(|| {
                Arc::new(SystemDevice {
                    include_hostname: self.include_hostname,
                })
            }),
            detail_options: self.detail_options,
            app_version: self.app_version,
            app_build: self.app_build,
            details: OnceLock::new(),
        })
    }
}

impl fmt::Debug for LicenseClientBuilder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LicenseClientBuilder")
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod endpoint_tests;
#[cfg(test)]
mod tests;
