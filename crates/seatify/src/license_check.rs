use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize};
use time::{OffsetDateTime, serde::rfc3339};

use crate::{LicenseReason, open_enum::open_enum};

/// The answer of a claim, a validation, a heartbeat, a spawn or a process heartbeat.
///
/// Decide on `valid`. A refused answer has a `reason`. When no license has the key, the answer has only the
/// reason. Every other refused answer also has the status, the license, the limits and the heartbeat
/// settings, so the application can show the status of a suspended or expired license.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LicenseCheck {
    /// It is `true` when the application can use the license.
    pub valid: bool,

    /// The state of the license. It is `None` when no license has the key. Do not decide on the status,
    /// because an expired license can still be valid.
    pub status: Option<LicenseStatus>,

    /// It is `true` when the expiry date and the grace period have passed. An expired license is still valid
    /// when the policy uses Keep access or Perpetual fallback.
    pub expired: bool,

    /// The cause when `valid` is `false`. It is `None` when `valid` is `true`.
    pub reason: Option<LicenseReason>,

    /// The license. It is `None` when no license has the key.
    pub license: Option<License>,

    /// The entitlements of the license. The list is empty in a refused answer and in the answer to a
    /// heartbeat, a spawn or a process heartbeat. Take the entitlements from a claim or a validation.
    pub entitlements: Vec<Entitlement>,

    /// The limits of the license. They are `None` when no license has the key.
    pub limits: Option<Limits>,

    /// The binding of the device. It is `None` when the policy does not bind devices, and in most refused
    /// answers.
    pub device: Option<DeviceBinding>,

    /// The heartbeat settings of the policy. They are `None` when no license has the key.
    pub heartbeat: Option<HeartbeatSettings>,

    /// The process of a spawn or a process heartbeat. It is `None` in every other answer.
    pub process: Option<ProcessBinding>,

    /// The process settings of the policy. They are `None` when no license has the key.
    pub process_heartbeat: Option<ProcessHeartbeatSettings>,

    /// The date on which the License API signed the answer. You can store it as the latest time that the
    /// application has read.
    pub signed_at: OffsetDateTime,
}

open_enum! {
    /// The state of a license.
    LicenseStatus {
        /// The license can be used, and its expiry date has not passed.
        Active = "active",

        /// The expiry date has passed, but the grace period has not ended.
        Grace = "grace",

        /// The expiry date and the grace period have passed.
        Expired = "expired",

        /// The vendor suspended the license.
        Suspended = "suspended",
    }
}

/// A license as the License API shows it. It never contains the license key.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct License {
    /// The ID of the license.
    pub id: String,

    /// The name of the license.
    pub name: Option<String>,

    /// The expiry date. It is `None` when the license does not expire.
    #[serde(default, with = "rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,

    /// The time of the first claim. It is `None` when the license was never claimed.
    #[serde(default, with = "rfc3339::option")]
    pub activated_at: Option<OffsetDateTime>,

    /// It is `true` for a trial license. Only [`LicenseClient::start_trial`] creates a trial license.
    ///
    /// [`LicenseClient::start_trial`]: crate::LicenseClient::start_trial
    #[serde(default)]
    pub trial: bool,
}

/// An entitlement of a license.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct Entitlement {
    /// The code of the entitlement. Check this value in the application.
    pub code: String,

    /// The name of the entitlement.
    pub name: String,
}

/// The limits of a license, with the overrides of the license applied. The value `None` means that there is
/// no limit.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct Limits {
    /// The limit on devices.
    pub max_devices: Option<u32>,

    /// The limit on seats.
    pub max_seats: Option<u32>,

    /// The limit on concurrent runs on each device.
    pub max_processes: Option<u32>,
}

/// The binding of the device to the license.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct DeviceBinding {
    /// The ID of the binding.
    pub id: String,

    /// The end of the heartbeat lease. It is `None` when the policy does not require heartbeats. This is not
    /// the expiry date of the license.
    #[serde(default, with = "rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,
}

/// A copy of the application that runs under the license on the device.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct ProcessBinding {
    /// The ID of the process in Seatify.
    pub id: String,

    /// The process ID that the application sent.
    #[serde(rename = "pid")]
    pub process_id: String,

    /// The end of the process lease. This is not the expiry date of the license.
    #[serde(with = "rfc3339")]
    pub expires_at: OffsetDateTime,
}

/// The heartbeat settings of a policy.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct HeartbeatSettings {
    /// It is `true` when the policy requires heartbeats.
    pub required: bool,

    /// The time between two heartbeats. It is `None` when heartbeats are not required.
    #[serde(default, rename = "interval_seconds", deserialize_with = "seconds")]
    pub interval: Option<Duration>,

    /// The extra time that the lease lasts after the interval. It is `None` when the policy has no heartbeat
    /// grace.
    #[serde(default, rename = "grace_seconds", deserialize_with = "seconds")]
    pub grace: Option<Duration>,
}

/// The process settings of a policy.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct ProcessHeartbeatSettings {
    /// It is `true` when Seatify counts the concurrent runs of the application.
    pub tracked: bool,

    /// The time between two process heartbeats. It is `None` when `tracked` is `false`.
    #[serde(default, rename = "interval_seconds", deserialize_with = "seconds")]
    pub interval: Option<Duration>,

    /// The extra time that the process lease lasts after the interval. It is `None` when the policy has no
    /// process grace.
    #[serde(default, rename = "grace_seconds", deserialize_with = "seconds")]
    pub grace: Option<Duration>,
}

// The API sends a number of 32 bits. A larger number could overflow a date that the SDK calculates.
pub(crate) fn seconds<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Duration>, D::Error> {
    let seconds = Option::<u32>::deserialize(deserializer)?;

    Ok(seconds.map(|seconds| Duration::from_secs(seconds.into())))
}

#[derive(Deserialize)]
pub(crate) struct LicenseCheckAnswer {
    pub(crate) valid: bool,
    status: Option<LicenseStatus>,
    expired: bool,
    reason: Option<LicenseReason>,
    license: Option<License>,
    entitlements: Vec<Entitlement>,
    limits: Option<Limits>,
    device: Option<DeviceBinding>,
    heartbeat: Option<HeartbeatSettings>,
    process: Option<ProcessBinding>,
    process_heartbeat: Option<ProcessHeartbeatSettings>,
}

impl LicenseCheckAnswer {
    pub(crate) fn into_check(self, signed_at: OffsetDateTime) -> LicenseCheck {
        LicenseCheck {
            valid: self.valid,
            status: self.status,
            expired: self.expired,
            reason: self.reason,
            license: self.license,
            entitlements: self.entitlements,
            limits: self.limits,
            device: self.device,
            heartbeat: self.heartbeat,
            process: self.process,
            process_heartbeat: self.process_heartbeat,
            signed_at,
        }
    }
}
