use time::OffsetDateTime;
use tokio::sync::mpsc;

use crate::{Entitlement, Error, LicenseReason, LicenseStatus, LicenseUser, Limits};

/// The state of the stored license of a [`LicenseManager`].
///
/// Decide on [`grants_access`](Self::grants_access). Use the variant to choose the window or the message for the
/// user. A later version of the SDK can add a variant, so handle a variant that you do not know like
/// [`Unlicensed`](Self::Unlicensed).
///
/// [`LicenseManager`]: crate::LicenseManager
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum LicenseState {
    /// [`LicenseManager::start`] has not finished yet.
    ///
    /// [`LicenseManager::start`]: crate::LicenseManager::start
    Loading,

    /// No license is stored. Ask the user for a license key and call [`LicenseManager::activate`], or call
    /// [`LicenseManager::start_trial`].
    ///
    /// [`LicenseManager::activate`]: crate::LicenseManager::activate
    /// [`LicenseManager::start_trial`]: crate::LicenseManager::start_trial
    Unlicensed,

    /// The License API or a valid license file confirmed the license.
    Licensed(ManagedLicense),

    /// The License API or a valid license file confirmed a trial that still runs. The `expires_at` of the license
    /// is the end of the trial.
    Trial(ManagedLicense),

    /// The trial has ended. The license key stays stored. Ask the user to buy a license, and call
    /// [`LicenseManager::activate`] with the paid license key.
    ///
    /// [`LicenseManager::activate`]: crate::LicenseManager::activate
    TrialEnded(ManagedLicense),

    /// The License API refused the stored license, or the stored license file shows an expired license. The
    /// license key stays stored. The manager stores the refusal, so a later start without a network shows the
    /// same state.
    ///
    /// [`LicenseReason::ProcessLimitReached`] means that the device already runs as many copies of the
    /// application as the policy allows. Ask the user to close another copy, and call
    /// [`LicenseManager::refresh`].
    ///
    /// [`LicenseManager::refresh`]: crate::LicenseManager::refresh
    Refused {
        /// The cause of the refusal.
        reason: LicenseReason,

        /// The license when it is known. It is `None` after a refusal without a license, such as
        /// [`LicenseReason::LicenseNotFound`].
        license: Option<ManagedLicense>,
    },

    /// A license is stored, but neither the License API nor a license file confirmed it. The error is the cause,
    /// such as [`Error::Network`] or [`Error::LicenseFileExpired`]. Ask the user to connect to the internet, and
    /// call [`LicenseManager::refresh`].
    ///
    /// Under a policy that requires heartbeats or counts concurrent runs, the state is also unverified when the
    /// License API has not confirmed this run, even with a valid license file.
    ///
    /// [`LicenseManager::refresh`]: crate::LicenseManager::refresh
    Unverified(Error),

    /// The stored license cannot be read or written. The error is the cause. Call [`LicenseManager::start`] again
    /// when the cause is gone. When the stored license is damaged, [`LicenseManager::activate`] replaces it, and
    /// [`LicenseManager::forget`] removes it.
    ///
    /// [`LicenseManager::start`]: crate::LicenseManager::start
    /// [`LicenseManager::activate`]: crate::LicenseManager::activate
    /// [`LicenseManager::forget`]: crate::LicenseManager::forget
    StorageUnavailable(Error),
}

impl LicenseState {
    /// Returns `true` for [`Licensed`](Self::Licensed) and [`Trial`](Self::Trial).
    #[must_use]
    pub fn grants_access(&self) -> bool {
        matches!(self, Self::Licensed(_) | Self::Trial(_))
    }

    /// Returns the license when it is known. A state that grants access always has a license.
    #[must_use]
    pub fn license(&self) -> Option<&ManagedLicense> {
        match self {
            Self::Licensed(license) | Self::Trial(license) | Self::TrialEnded(license) => {
                Some(license)
            }
            Self::Refused { license, .. } => license.as_ref(),
            Self::Loading
            | Self::Unlicensed
            | Self::Unverified(_)
            | Self::StorageUnavailable(_) => None,
        }
    }
}

/// The license of a [`LicenseManager`].
///
/// [`LicenseManager`]: crate::LicenseManager
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ManagedLicense {
    /// The license key, without spaces around it and in upper case.
    pub license_key: String,

    /// The user of the activation. It is `None` when the activation had no user.
    pub user: Option<LicenseUser>,

    /// The ID of the license.
    pub id: String,

    /// The name of the license.
    pub name: Option<String>,

    /// The state of the license. Do not decide on the status, because an expired license can still grant access.
    pub status: LicenseStatus,

    /// It is `true` when the expiry date and the grace period have passed. An expired license still grants access
    /// when the policy uses Keep access or Perpetual fallback.
    pub expired: bool,

    /// The expiry date. It is `None` when the license does not expire.
    pub expires_at: Option<OffsetDateTime>,

    /// The entitlements of the license.
    pub entitlements: Vec<Entitlement>,

    /// The limits of the license.
    pub limits: Limits,

    /// The time when Seatify last confirmed the license. This is the signed date of the last answer, or the issue
    /// time of the license file when the License API could not be reached.
    pub verified_at: OffsetDateTime,

    /// The time until which the license works without the License API. It is `None` when no license file is stored.
    pub license_file_expires_at: Option<OffsetDateTime>,
}

/// Gives each state of a [`LicenseManager`]. [`LicenseManager::updates`] creates it.
///
/// [`LicenseManager`]: crate::LicenseManager
/// [`LicenseManager::updates`]: crate::LicenseManager::updates
#[derive(Debug)]
pub struct StateUpdates(pub(crate) mpsc::UnboundedReceiver<LicenseState>);

impl StateUpdates {
    /// Waits for the next state. The first call returns the state at the time of [`LicenseManager::updates`]. The
    /// result is `None` after the application has dropped the manager.
    ///
    /// [`LicenseManager::updates`]: crate::LicenseManager::updates
    pub async fn next(&mut self) -> Option<LicenseState> {
        self.0.recv().await
    }
}
