use std::{fmt, path::PathBuf, pin::Pin, sync::Arc, time::Duration};

use http::HeaderMap;
use time::OffsetDateTime;
use tokio::{
    sync::{Mutex, OwnedMutexGuard},
    time::{Instant, timeout, timeout_at},
};

use crate::{
    DeviceSource, Error, LicenseClient, LicenseClientBuilder, LicenseFileAlgorithm, LicenseState,
    LicenseStore, LicenseUser, StateUpdates, Transport,
    call_signal::CallSignal,
    clock::{Clock, SystemClock},
    distribution_client::license_headers,
    file_store::FileStore,
    stored_license::StoredLicenses,
};

use self::{background::plan_work, session::Session, shown::Shown};

mod background;
mod session;
mod shown;

// A start without a valid license file waits for the License API. A network that does not answer must not keep the
// state at loading for the 60 seconds of a client.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);

// A program that ends must not wait long for its last requests. A command-line tool often runs for less time than
// one request. Without this wait, the tool would never see a revocation or get a new license file.
const STOP_TIMEOUT: Duration = Duration::from_secs(2);

// A validation that the stop ended needs a moment to give up its turn.
const STOP_GRACE: Duration = Duration::from_secs(1);

const DEFAULT_REFRESH_INTERVAL: Duration = Duration::from_secs(7 * 24 * 3600);
const DEFAULT_RETRY_INTERVAL: Duration = Duration::from_secs(3600);

type Work<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The request of [`LicenseManager::activate`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ActivateRequest {
    /// The license key that the user entered. Spaces around the key and its case are ignored.
    pub license_key: String,

    /// The person who uses the license. Set it when the policy binds users. The manager stores the user and sends
    /// it again in a later claim.
    pub user: Option<LicenseUser>,
}

impl ActivateRequest {
    /// Creates a request for a license key.
    pub fn new(license_key: impl Into<String>) -> Self {
        Self {
            license_key: license_key.into(),
            user: None,
        }
    }

    /// Sets the person who uses the license.
    #[must_use]
    pub fn user(mut self, user: LicenseUser) -> Self {
        self.user = Some(user);
        self
    }
}

/// The request of [`LicenseManager::start_trial`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ManagedTrialRequest {
    /// The person who uses the trial. Seatify stores the user when the trial is created.
    pub user: Option<LicenseUser>,
}

impl ManagedTrialRequest {
    /// Creates a request without a user.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the person who uses the trial.
    #[must_use]
    pub fn user(mut self, user: LicenseUser) -> Self {
        self.user = Some(user);
        self
    }
}

/// The request of [`LicenseManager::import_license`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ImportLicenseRequest {
    /// The license key. Spaces around the key and its case are ignored.
    pub license_key: String,

    /// The license file that the application stored.
    pub license_file: String,

    /// The user of the earlier claim. Set it when the policy binds users.
    pub user: Option<LicenseUser>,

    /// The latest time that the application has seen. Leave it out when the application has not stored one.
    pub latest_seen_at: Option<OffsetDateTime>,
}

impl ImportLicenseRequest {
    /// Creates a request for a license key and its license file.
    pub fn new(license_key: impl Into<String>, license_file: impl Into<String>) -> Self {
        Self {
            license_key: license_key.into(),
            license_file: license_file.into(),
            user: None,
            latest_seen_at: None,
        }
    }

    /// Sets the user of the earlier claim.
    #[must_use]
    pub fn user(mut self, user: LicenseUser) -> Self {
        self.user = Some(user);
        self
    }

    /// Sets the latest time that the application has seen.
    #[must_use]
    pub fn latest_seen_at(mut self, latest_seen_at: OffsetDateTime) -> Self {
        self.latest_seen_at = Some(latest_seen_at);
        self
    }
}

/// Keeps the license of the application on this device.
///
/// The manager stores the license key, the user and the license file. It confirms the license with the License
/// API. When the License API cannot be reached, it checks the stored license file instead.
///
/// Call [`start`](Self::start) when the application starts and [`stop`](Self::stop) when it ends. Read the result
/// from [`state`](Self::state), or follow it with [`updates`](Self::updates). Between the two calls, the manager
/// validates the license again, sends the heartbeats and renews the license file in the background.
///
/// ```no_run
/// # async fn run() -> Result<(), seatify::Error> {
/// use seatify::{ActivateRequest, LicenseFileAlgorithm, LicenseManager};
///
/// let manager = LicenseManager::builder("<product id>", "<publishable key>")
///     .signing_key("<key id>", "<public key in Base64>")
///     .license_file_algorithm(LicenseFileAlgorithm::Encrypted)
///     .app_version(env!("CARGO_PKG_VERSION"))
///     .build()?;
///
/// manager.start().await;
/// if !manager.state().grants_access() {
///     manager.activate(ActivateRequest::new("<license key>")).await?;
/// }
///
/// manager.stop().await;
/// # Ok(())
/// # }
/// ```
///
/// The calls run one at a time, in the order in which they arrive. When the application drops the future of a
/// call, its requests end. The manager then finishes the call in the background as if the network had failed, so
/// the state and the stored license stay correct.
///
/// A call needs a Tokio runtime, and the work in the background runs on the runtime of the latest call. The work ends
/// when the application drops the manager. Only [`stop`](Self::stop) gives up the device slot or the process.
///
/// Several copies of the application can share one stored license. A copy never writes a license back that another
/// copy released or replaced.
pub struct LicenseManager {
    session: Arc<Mutex<Session>>,
    shown: Arc<Shown>,
    device: Arc<dyn DeviceSource>,
}

impl LicenseManager {
    /// Starts the configuration of a manager with the ID of the product and its publishable key.
    pub fn builder(
        product_id: impl Into<String>,
        publishable_key: impl Into<String>,
    ) -> LicenseManagerBuilder {
        LicenseManagerBuilder {
            product_id: product_id.into(),
            client: LicenseClient::builder(publishable_key).timeout(DEFAULT_TIMEOUT),
            algorithm: None,
            store_dir: None,
            store: None,
            refresh_interval: DEFAULT_REFRESH_INTERVAL,
            retry_interval: DEFAULT_RETRY_INTERVAL,
            clock: Arc::new(SystemClock),
        }
    }

    /// Returns the current state. The state is [`LicenseState::Loading`] until [`start`](Self::start) has finished.
    #[must_use]
    pub fn state(&self) -> LicenseState {
        self.shown.state()
    }

    /// Returns the updates of the state. They start with the current state, and then they give each new state.
    ///
    /// ```no_run
    /// # async fn follow(manager: &seatify::LicenseManager) {
    /// let mut updates = manager.updates();
    /// while let Some(state) = updates.next().await {
    ///     println!("The application can be used: {}", state.grants_access());
    /// }
    /// # }
    /// ```
    #[must_use]
    pub fn updates(&self) -> StateUpdates {
        self.shown.updates()
    }

    /// Returns the license key of the stored license. It is `None` when no license is stored, before
    /// [`start`](Self::start) has loaded the license, and in [`LicenseState::StorageUnavailable`].
    ///
    /// Seatify has not necessarily confirmed the key. After [`LicenseReason::NotClaimed`], this device was
    /// released, such as from the dashboard. Activate the stored license to claim it again:
    ///
    /// ```no_run
    /// # async fn activate_again(manager: &seatify::LicenseManager) -> Result<(), seatify::Error> {
    /// use seatify::ActivateRequest;
    ///
    /// if let Some(license_key) = manager.stored_license_key() {
    ///     let mut request = ActivateRequest::new(license_key);
    ///     request.user = manager.stored_user();
    ///     manager.activate(request).await?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [`LicenseReason::NotClaimed`]: crate::LicenseReason::NotClaimed
    #[must_use]
    pub fn stored_license_key(&self) -> Option<String> {
        self.shown.license().map(|(license_key, _)| license_key)
    }

    /// Returns the user of the stored license. It is `None` when the license has no user. The user is known in the
    /// same states as [`stored_license_key`](Self::stored_license_key).
    #[must_use]
    pub fn stored_user(&self) -> Option<LicenseUser> {
        self.shown.license().and_then(|(_, user)| user)
    }

    /// Returns the error of the latest validation or check-out that failed. It is `None` when the latest one
    /// succeeded.
    ///
    /// A validation that fails does not change the state while a valid license file is stored. Warn the user when
    /// there is an error and the `license_file_expires_at` of the license is near.
    ///
    /// A refusal is an answer and clears the error. A heartbeat that fails does not set the error, because the state
    /// becomes [`LicenseState::Unverified`] when the lease ends. The methods [`activate`](Self::activate),
    /// [`start_trial`](Self::start_trial) and [`import_license`](Self::import_license) return their own errors and
    /// never set this one.
    #[must_use]
    pub fn last_error(&self) -> Option<Error> {
        self.shown.last_error()
    }

    /// Returns `true` while the manager tries a failed [`start_trial`](Self::start_trial) again. Tell the user that
    /// the trial starts when the device is online.
    ///
    /// The result becomes `false` when the trial has started, and also when Seatify refused the trial. Call
    /// [`start_trial`](Self::start_trial) again to get the error of a refusal.
    #[must_use]
    pub fn is_trial_start_pending(&self) -> bool {
        self.shown.trial_start_pending()
    }

    /// Loads the stored license and decides the state. The manager then keeps the license valid in the background
    /// until [`stop`](Self::stop).
    ///
    /// A valid license file grants access without waiting for the network. The manager then validates the license in
    /// the background, so a refusal can change the state after the call has ended. Without a valid license file, the
    /// call waits for the validation. When the policy requires heartbeats or counts concurrent runs, it also waits
    /// for these requests.
    ///
    /// The call does not fail, because the state has the result.
    pub async fn start(&self) {
        self.run(|session, signal| Box::pin(session.start(signal)))
            .await;
    }

    /// Claims the license for this device, checks out a license file and stores both.
    ///
    /// The activation replaces a stored license of another key without a release. Call [`release`](Self::release)
    /// first to free its device slot.
    ///
    /// A device that already runs too many copies of the application is not an error. The license is then stored, and
    /// the state is [`LicenseState::Refused`] with [`LicenseReason::ProcessLimitReached`]. A check-out that fails on
    /// the network is not an error either. The license is then stored without a file, and the manager tries the
    /// check-out again after the [`retry_interval`](LicenseManagerBuilder::retry_interval).
    ///
    /// # Errors
    ///
    /// The call returns [`Error::LicenseRefused`] when Seatify refuses the license, [`Error::InvalidLicenseFile`]
    /// when the policy uses another algorithm than the manager, [`Error::StorageUnavailable`] when the license
    /// cannot be stored, and the errors of a request. After an error, the state and the stored license do not
    /// change.
    ///
    /// [`LicenseReason::ProcessLimitReached`]: crate::LicenseReason::ProcessLimitReached
    pub async fn activate(&self, request: ActivateRequest) -> Result<(), Error> {
        self.run(|session, signal| Box::pin(session.activate(request, signal)))
            .await
    }

    /// Starts the trial of the product on this device and stores the trial license.
    ///
    /// Each device gets one trial of the product. A device that starts the trial again gets the same trial with its
    /// original end, even after its stored license was deleted.
    ///
    /// A running trial gives [`LicenseState::Trial`]. An ended trial gives [`LicenseState::TrialEnded`], and a
    /// suspended trial gives [`LicenseState::Refused`]. These two cases are not errors, and the license key is
    /// stored.
    ///
    /// When Seatify cannot be reached, the call returns an error, and the manager sends the start again after the
    /// [`retry_interval`](LicenseManagerBuilder::retry_interval) until Seatify answers.
    /// [`is_trial_start_pending`](Self::is_trial_start_pending) is then `true`. These calls end the pending start:
    /// [`activate`](Self::activate), [`import_license`](Self::import_license), [`release`](Self::release),
    /// [`forget`](Self::forget) and [`stop`](Self::stop). The manager does not store a pending start, so call this
    /// method again when the application starts the next time.
    ///
    /// The manager does not send the start again when the application drops the future of this call, such as with
    /// `tokio::time::timeout`. Use [`timeout`](LicenseManagerBuilder::timeout) to limit the time of a request.
    ///
    /// # Errors
    ///
    /// The call returns [`Error::LicenseRefused`] when the device has no trial and Seatify refuses a new one,
    /// [`Error::LicenseAlreadyStored`] when the stored license is not a trial, and the errors of
    /// [`activate`](Self::activate). After an error, the state and the stored license do not change.
    pub async fn start_trial(&self, request: ManagedTrialRequest) -> Result<(), Error> {
        self.run(|session, signal| Box::pin(session.try_trial_start(request, signal)))
            .await
    }

    /// Takes over a license that this device has already claimed, such as a license that the application stored
    /// before it used the manager.
    ///
    /// The import needs a valid license file and no network. The manager validates the license in the background
    /// after the call has ended. Use [`activate`](Self::activate) for a new license.
    ///
    /// # Errors
    ///
    /// The call returns [`Error::LicenseAlreadyStored`] when the manager already stores a license, the error of the
    /// license file when the file cannot be used, and [`Error::LicenseRefused`] when the file shows an expired
    /// license. After an error, the state and the stored license do not change.
    pub async fn import_license(&self, request: ImportLicenseRequest) -> Result<(), Error> {
        self.run(|session, signal| Box::pin(session.import_license(request, signal)))
            .await
    }

    /// Validates the stored license with the License API. The call checks out a new license file when the stored file
    /// is older than the [`refresh_interval`](LicenseManagerBuilder::refresh_interval), expires soon or no longer
    /// shows the license.
    ///
    /// The manager validates the license by itself. Call this method when the user asks for it, such as after the user
    /// closed another copy of the application. A refusal is not an error, because the state has the reason. The call
    /// sends no request when no license is stored.
    ///
    /// # Errors
    ///
    /// The call returns the errors of a request when the License API cannot be reached. A valid license file then
    /// keeps the access. The call returns [`Error::StorageUnavailable`] when the license cannot be stored.
    pub async fn refresh(&self) -> Result<(), Error> {
        self.run(|session, signal| Box::pin(session.refresh(signal)))
            .await
    }

    /// Frees the device slot and removes the stored license. Call it when the user moves the license to another
    /// device. The state becomes [`LicenseState::Unlicensed`].
    ///
    /// A trial stays on its device, so the manager removes a stored trial without a request. The call sends no
    /// request when no license is stored, or before [`start`](Self::start) has loaded the license.
    ///
    /// # Errors
    ///
    /// The call returns [`Error::LicenseRefused`] when Seatify refuses the release, [`Error::StorageUnavailable`]
    /// when the stored license cannot be removed, and the errors of a request. After an error, the stored license
    /// stays, so the user can release the device later.
    pub async fn release(&self) -> Result<(), Error> {
        self.run(|session, signal| Box::pin(session.release(signal)))
            .await
    }

    /// Removes the stored license without a request. The state becomes [`LicenseState::Unlicensed`]. The device
    /// keeps its device slot, and a later activation on this device uses the same slot.
    ///
    /// The call also removes a stored license that cannot be read.
    ///
    /// # Errors
    ///
    /// The call returns [`Error::StorageUnavailable`] when the stored license cannot be removed.
    pub async fn forget(&self) -> Result<(), Error> {
        self.run(|session, _| Box::pin(session.forget())).await
    }

    /// Ends the work in the background and gives up the license on this device until the next start. Call it before
    /// the program ends.
    ///
    /// Under a policy that requires heartbeats, the manager releases the device slot, and the next start claims it
    /// again. Under a policy that counts concurrent runs, the manager reports the exit of this process. The license
    /// key stays stored, and the state does not change.
    ///
    /// The call also gives the validation in the background time to finish. It waits for about two seconds at most,
    /// and it does not fail.
    pub async fn stop(&self) {
        let deadline = Instant::now() + STOP_TIMEOUT;
        let mut turn = Box::pin(self.session.clone().lock_owned());

        let session = match timeout_at(deadline, turn.as_mut()).await {
            Ok(session) => session,
            Err(_) => {
                self.shown.end_background();

                // The canceled work ends quickly. The latest seen time can then still be stored.
                match timeout(STOP_GRACE, turn.as_mut()).await {
                    Ok(session) => session,
                    Err(_) => {
                        // A call of the application still runs. It must not start the schedule again after this stop.
                        tokio::spawn(async move {
                            turn.await.end_schedule();
                        });
                        return;
                    }
                }
            }
        };

        self.finish(session, move |session, signal| {
            Box::pin(session.stop(signal, deadline))
        })
        .await;
    }

    /// Returns the headers that an updater must send, so Seatify can check the license before it offers an update.
    /// Pass them to `tauri-plugin-updater`, or send them with a download. A request of a [`DistributionClient`]
    /// sends the same headers by itself.
    ///
    /// The headers have the license key, so send them only to Seatify. Read them again before each check, because the
    /// license can change. The map is empty when no license is stored, and before [`start`](Self::start) has loaded
    /// the license.
    ///
    /// [`DistributionClient`]: crate::DistributionClient
    #[must_use]
    pub fn update_headers(&self) -> HeaderMap {
        // The device is only for the activity of the license, so it must never stop an update.
        let device = self.device.device().ok();

        // Seatify has accepted the stored key before, so a header can carry it.
        self.stored_license_key()
            .and_then(|license_key| license_headers(&license_key, device.as_ref()).ok())
            .unwrap_or_default()
    }

    /// Tells the manager that the network came back. The manager then immediately runs the work that failed on the
    /// network, and it does not wait for the time of the next try. The call has no effect before
    /// [`start`](Self::start) and after [`stop`](Self::stop).
    ///
    /// The call waits only for its turn. The work runs in the background.
    pub async fn notify_network_available(&self) {
        self.run(|session, _| Box::pin(async { session.handle_network_available() }))
            .await;
    }

    /// Tells the manager that the device woke up, or that the user came back to the application. The manager then
    /// immediately runs the work that is due. It also tries a pending trial start again, and it checks again whether
    /// another copy of the application still uses the last process slot. The call has no effect before
    /// [`start`](Self::start) and after [`stop`](Self::stop).
    ///
    /// The call waits only for its turn. The work runs in the background. The manager also looks for due work each
    /// minute, so an application without a window does not need this call.
    pub async fn notify_active(&self) {
        self.run(|session, _| Box::pin(async { session.handle_active() }))
            .await;
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl for<'a> FnOnce(&'a mut Session, &'a CallSignal) -> Work<'a, T> + Send + 'static,
    ) -> T {
        let session = self.session.clone().lock_owned().await;

        self.finish(session, work).await
    }

    // A dropped future would stop between two steps, such as between the claim and the save. The work therefore runs
    // in a task of its own, and only its requests end with the future.
    async fn finish<T: Send + 'static>(
        &self,
        mut session: OwnedMutexGuard<Session>,
        work: impl for<'a> FnOnce(&'a mut Session, &'a CallSignal) -> Work<'a, T> + Send + 'static,
    ) -> T {
        let (guard, signal) = CallSignal::for_call();
        let sessions = self.session.clone();

        let result = tokio::spawn(async move {
            let result = work(&mut session, &signal).await;
            plan_work(&sessions, &mut session);
            result
        })
        .await;
        drop(guard);

        result.expect("The work of the license manager panicked.")
    }
}

impl fmt::Debug for LicenseManager {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LicenseManager")
            .finish_non_exhaustive()
    }
}

/// Configures a [`LicenseManager`].
#[must_use]
pub struct LicenseManagerBuilder {
    product_id: String,
    client: LicenseClientBuilder,
    algorithm: Option<LicenseFileAlgorithm>,
    store_dir: Option<PathBuf>,
    store: Option<Arc<dyn LicenseStore>>,
    refresh_interval: Duration,
    retry_interval: Duration,
    clock: Arc<dyn Clock>,
}

impl LicenseManagerBuilder {
    /// Sets the embedded key that Seatify signs the answers and the license files with. The public key is an
    /// Ed25519 key in Base64. A manager needs this key.
    pub fn signing_key(mut self, key_id: impl Into<String>, public_key: impl Into<String>) -> Self {
        self.client = self.client.signing_key(key_id, public_key);
        self
    }

    /// Adds an embedded key from before a rotation. License files keep the signature of the old key.
    pub fn older_signing_key(
        mut self,
        key_id: impl Into<String>,
        public_key: impl Into<String>,
    ) -> Self {
        self.client = self.client.older_signing_key(key_id, public_key);
        self
    }

    /// Sets the algorithm of the license files of the policy. Leave it out when the policy does not allow offline
    /// validation. The manager then checks out no license file.
    pub fn license_file_algorithm(mut self, algorithm: LicenseFileAlgorithm) -> Self {
        self.algorithm = Some(algorithm);
        self
    }

    /// Changes the folder of the stored license. Set it for a program without a user, such as a system service. The
    /// default is the folder `seatify` in `~/Library/Application Support` on macOS, in `%LocalAppData%` on Windows,
    /// and in `$XDG_CONFIG_HOME` or `~/.config` on Linux.
    pub fn store_dir(mut self, store_dir: impl Into<PathBuf>) -> Self {
        self.store_dir = Some(store_dir.into());
        self
    }

    /// Keeps the license in another place than a file. The manager then ignores [`store_dir`](Self::store_dir).
    pub fn store(mut self, store: impl LicenseStore + 'static) -> Self {
        self.store = Some(Arc::new(store));
        self
    }

    /// Changes the time after which the manager validates the license again. The default is seven days. The manager
    /// also validates the license at its expiry date, at the end of its grace period, and when a quarter of the
    /// lifetime of the license file is left.
    pub fn refresh_interval(mut self, refresh_interval: Duration) -> Self {
        self.refresh_interval = refresh_interval;
        self
    }

    /// Changes the time that the manager waits after a validation that failed, and after
    /// [`LicenseReason::ProcessLimitReached`]. The default is one hour. After [`Error::RateLimited`], Seatify can ask
    /// for a longer wait of up to one day.
    ///
    /// [`LicenseReason::ProcessLimitReached`]: crate::LicenseReason::ProcessLimitReached
    pub fn retry_interval(mut self, retry_interval: Duration) -> Self {
        self.retry_interval = retry_interval;
        self
    }

    /// Changes the address of the License API. The default is `https://license.seatify.dev`.
    pub fn base_url(mut self, base_url: impl Into<String>) -> Self {
        self.client = self.client.base_url(base_url);
        self
    }

    /// Changes the time after which a request fails. The default is 15 seconds.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.client = self.client.timeout(timeout);
        self
    }

    /// Replaces the [`HttpTransport`] that sends the requests.
    ///
    /// [`HttpTransport`]: crate::HttpTransport
    pub fn transport(mut self, transport: impl Transport + 'static) -> Self {
        self.client = self.client.transport(transport);
        self
    }

    /// Sets the device that the manager sends. The default is the device of [`Device::system`].
    ///
    /// Pass a [`Device`] with your own fingerprint, or a function that returns one.
    ///
    /// [`Device`]: crate::Device
    /// [`Device::system`]: crate::Device::system
    pub fn device(mut self, device: impl DeviceSource + 'static) -> Self {
        self.client = self.client.device(device);
        self
    }

    /// Sends the name of the device as the hostname. The name often contains the name of a person, such as
    /// "Anna's MacBook Pro". The manager ignores this option when the application sets its own device.
    pub fn include_hostname(mut self) -> Self {
        self.client = self.client.include_hostname();
        self
    }

    /// Sets the version of the application, such as "2.4.1". The dashboard counts the devices for each version.
    /// Most applications pass `env!("CARGO_PKG_VERSION")`.
    pub fn app_version(mut self, app_version: impl Into<String>) -> Self {
        self.client = self.client.app_version(app_version);
        self
    }

    /// Sets the build of the application, such as "812".
    pub fn app_build(mut self, app_build: impl Into<String>) -> Self {
        self.client = self.client.app_build(app_build);
        self
    }

    /// Stops the manager from sending the platform, the version of the operating system and the architecture of the
    /// processor.
    pub fn omit_platform(mut self) -> Self {
        self.client = self.client.omit_platform();
        self
    }

    /// Sends the model of the device, such as "Mac15,3" or "XPS 15 9530".
    pub fn include_model(mut self) -> Self {
        self.client = self.client.include_model();
        self
    }

    /// Sends the preferred language of the user as a language tag, such as "de-DE".
    pub fn include_locale(mut self) -> Self {
        self.client = self.client.include_locale();
        self
    }

    // The crate `tauri-plugin-seatify` knows better defaults than this crate. An option of the application wins.
    #[doc(hidden)]
    pub fn app_defaults(
        mut self,
        user_agent: &'static str,
        app_version: String,
        store_dir: Option<PathBuf>,
    ) -> Self {
        self.client.options.user_agent = user_agent;
        self.client.app_version.get_or_insert(app_version);
        self.store_dir = self.store_dir.or(store_dir);
        self
    }

    /// Creates the manager. Call [`LicenseManager::start`] next.
    ///
    /// # Errors
    ///
    /// The call returns [`Error::MissingProductId`] when the product ID is empty, [`Error::InvalidInterval`] when an
    /// interval is zero, and the errors of [`LicenseClientBuilder::build`].
    pub fn build(self) -> Result<LicenseManager, Error> {
        if self.product_id.is_empty() {
            return Err(Error::MissingProductId);
        }
        if self.refresh_interval.is_zero() || self.retry_interval.is_zero() {
            return Err(Error::InvalidInterval);
        }
        let store = self
            .store
            .unwrap_or_else(|| Arc::new(FileStore::new(self.store_dir, &self.product_id)));
        let shown = Arc::new(Shown::new());
        let client = self.client.build()?;

        Ok(LicenseManager {
            device: client.device.clone(),
            session: Arc::new(Mutex::new(Session::new(
                client,
                self.algorithm,
                StoredLicenses(store),
                self.clock,
                shown.clone(),
                self.refresh_interval,
                self.retry_interval,
            ))),
            shown,
        })
    }
}

impl fmt::Debug for LicenseManagerBuilder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LicenseManagerBuilder")
            .field("product_id", &self.product_id)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod harness;
#[cfg(test)]
mod tests;
