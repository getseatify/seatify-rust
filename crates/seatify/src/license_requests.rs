use std::time::Duration;

use serde::Serialize;
use time::OffsetDateTime;

use crate::{
    Device, LicenseCheck, LicenseReason, LicenseUser,
    details::{AppDetails, DeviceDetails},
};

/// The request of [`LicenseClient::claim`].
///
/// [`LicenseClient::claim`]: crate::LicenseClient::claim
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClaimRequest {
    /// The license key that the user entered. The client removes spaces around the key and changes it to
    /// upper case.
    pub license_key: String,

    /// The person who uses the license. The claim answers [`LicenseReason::CustomerRequired`] when the policy
    /// binds users and the request has no user.
    pub user: Option<LicenseUser>,

    /// The device of this request. The default is the device of the client.
    pub device: Option<Device>,
}

impl ClaimRequest {
    /// Creates a request for a license key.
    pub fn new(license_key: impl Into<String>) -> Self {
        Self {
            license_key: license_key.into(),
            user: None,
            device: None,
        }
    }

    /// Sets the person who uses the license.
    #[must_use]
    pub fn user(mut self, user: LicenseUser) -> Self {
        self.user = Some(user);
        self
    }

    /// Sets the device of this request.
    #[must_use]
    pub fn device(mut self, device: Device) -> Self {
        self.device = Some(device);
        self
    }
}

/// The request of [`LicenseClient::validate`], [`LicenseClient::heartbeat`], [`LicenseClient::release`] and
/// [`LicenseClient::check_out`].
///
/// [`LicenseClient::validate`]: crate::LicenseClient::validate
/// [`LicenseClient::heartbeat`]: crate::LicenseClient::heartbeat
/// [`LicenseClient::release`]: crate::LicenseClient::release
/// [`LicenseClient::check_out`]: crate::LicenseClient::check_out
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LicenseRequest {
    /// The license key that the device claimed. The client removes spaces around the key and changes it to
    /// upper case.
    pub license_key: String,

    /// The device of this request. The default is the device of the client.
    pub device: Option<Device>,
}

impl LicenseRequest {
    /// Creates a request for a license key.
    pub fn new(license_key: impl Into<String>) -> Self {
        Self {
            license_key: license_key.into(),
            device: None,
        }
    }

    /// Sets the device of this request.
    #[must_use]
    pub fn device(mut self, device: Device) -> Self {
        self.device = Some(device);
        self
    }
}

/// The request of [`LicenseClient::start_trial`].
///
/// [`LicenseClient::start_trial`]: crate::LicenseClient::start_trial
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct StartTrialRequest {
    /// The person who starts the trial. Seatify stores the user on the trial license when the trial is
    /// created. A trial takes no seat.
    pub user: Option<LicenseUser>,

    /// The device of the trial. The default is the device of the client.
    pub device: Option<Device>,
}

impl StartTrialRequest {
    /// Creates a request without a user.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the person who starts the trial.
    #[must_use]
    pub fn user(mut self, user: LicenseUser) -> Self {
        self.user = Some(user);
        self
    }

    /// Sets the device of the trial.
    #[must_use]
    pub fn device(mut self, device: Device) -> Self {
        self.device = Some(device);
        self
    }
}

/// The request of [`LicenseClient::spawn_process`], [`LicenseClient::process_heartbeat`] and
/// [`LicenseClient::exit_process`].
///
/// [`LicenseClient::spawn_process`]: crate::LicenseClient::spawn_process
/// [`LicenseClient::process_heartbeat`]: crate::LicenseClient::process_heartbeat
/// [`LicenseClient::exit_process`]: crate::LicenseClient::exit_process
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProcessRequest {
    /// The license key that the device claimed. The client removes spaces around the key and changes it to
    /// upper case.
    pub license_key: String,

    /// The ID of this copy of the application on the device. The default is the process ID from the operating
    /// system. Send the same ID in the spawn, the process heartbeats and the exit.
    pub process_id: String,

    /// The device of this request. The default is the device of the client.
    pub device: Option<Device>,
}

impl ProcessRequest {
    /// Creates a request for a license key and for the process that runs now.
    pub fn new(license_key: impl Into<String>) -> Self {
        Self {
            license_key: license_key.into(),
            process_id: std::process::id().to_string(),
            device: None,
        }
    }

    /// Sets the ID of this copy of the application.
    #[must_use]
    pub fn process_id(mut self, process_id: impl Into<String>) -> Self {
        self.process_id = process_id.into();
        self
    }

    /// Sets the device of this request.
    #[must_use]
    pub fn device(mut self, device: Device) -> Self {
        self.device = Some(device);
        self
    }
}

/// The answer of [`LicenseClient::start_trial`].
///
/// A running trial has a valid `check` and a `license_key`. An ended or a suspended trial also has its license
/// key, and `check` has the reason. Store the license key in both cases. The vendor can extend or reinstate the
/// trial, and a later validation then shows the trial again.
///
/// [`LicenseClient::start_trial`]: crate::LicenseClient::start_trial
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TrialStart {
    /// The license key of the trial license. It is `None` when the device has no trial and the start was
    /// refused.
    pub license_key: Option<String>,

    /// The license check of the trial license. Decide on its `valid`.
    pub check: LicenseCheck,
}

/// The answer of [`LicenseClient::release`].
///
/// [`LicenseClient::release`]: crate::LicenseClient::release
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LicenseRelease {
    /// It is `true` when Seatify removed the binding of the device.
    pub released: bool,

    /// The cause when `released` is `false`. It is `None` when `released` is `true`.
    ///
    /// After [`LicenseReason::NotClaimed`], the device holds no device slot. The application can remove the
    /// stored license key, as after a successful release.
    pub reason: Option<LicenseReason>,

    /// The date on which the License API signed the answer.
    pub signed_at: OffsetDateTime,
}

/// The answer of [`LicenseClient::check_out`].
///
/// Decide on `valid`. When it is `true`, store `license_file` on the device next to the license key, and replace
/// the stored file. Open the stored file with [`open_license_file`] when the License API cannot be reached.
///
/// [`LicenseClient::check_out`]: crate::LicenseClient::check_out
/// [`open_license_file`]: crate::open_license_file
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LicenseCheckOut {
    /// It is `true` when Seatify issued a license file.
    pub valid: bool,

    /// The cause when `valid` is `false`. It is `None` when `valid` is `true`.
    ///
    /// After [`LicenseReason::Suspended`] or [`LicenseReason::Expired`], remove the stored license file. After
    /// [`LicenseReason::NotClaimed`], claim the license again and check out again.
    pub reason: Option<LicenseReason>,

    /// The license file. It is `None` when `valid` is `false`. The file is text that starts with the line
    /// `-----BEGIN SEATIFY LICENSE FILE-----`.
    pub license_file: Option<String>,

    /// The time when Seatify issued the file. It is `None` when `valid` is `false`.
    pub issued_at: Option<OffsetDateTime>,

    /// The time when the file expires. It is `None` when `valid` is `false`. This is not the expiry date of
    /// the license. Check out a new file before this time.
    pub expires_at: Option<OffsetDateTime>,

    /// The lifetime of the file. It is `None` when `valid` is `false`.
    pub ttl: Option<Duration>,

    /// The date on which the License API signed the answer. You can store it as the latest time that the
    /// application has seen.
    pub signed_at: OffsetDateTime,
}

/// The answer of [`LicenseClient::exit_process`].
///
/// [`LicenseClient::exit_process`]: crate::LicenseClient::exit_process
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProcessExit {
    /// It is `true` when Seatify removed the process.
    pub exited: bool,

    /// The cause when `exited` is `false`. It is `None` when `exited` is `true`.
    ///
    /// After [`LicenseReason::NotClaimed`] or [`LicenseReason::ProcessNotSpawned`], the process holds no
    /// process slot. The application does not need to report the exit again.
    pub reason: Option<LicenseReason>,

    /// The date on which the License API signed the answer.
    pub signed_at: OffsetDateTime,
}

#[derive(Serialize)]
pub(crate) struct RequestBody<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) key: Option<String>,
    pub(crate) device: DeviceBody<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) user: Option<LicenseUser>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) app: Option<&'a AppDetails>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) process: Option<ProcessBody>,
}

#[derive(Serialize)]
pub(crate) struct DeviceBody<'a> {
    pub(crate) fingerprint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) hostname: Option<String>,
    #[serde(flatten)]
    pub(crate) details: Option<&'a DeviceDetails>,
}

#[derive(Serialize)]
pub(crate) struct ProcessBody {
    pub(crate) pid: String,
}
