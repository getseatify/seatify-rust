use std::time::Duration;

use serde::{Deserialize, Deserializer};
use time::{OffsetDateTime, serde::rfc3339};

use crate::{
    Entitlement, Error, HeartbeatSettings, LicenseReason, LicenseStatus, Limits,
    ProcessHeartbeatSettings, open_enum::open_enum,
};

// The clock of a device is often a few seconds behind the clock of Seatify.
const MAX_CLOCK_SKEW: Duration = Duration::from_secs(300);

/// The contents of a license file that passed the checks of [`open_license_file`].
///
/// The contents hold the license as it was at check-out. Call [`check`](Self::check) to work out the status of
/// the license at the current time. Then use the entitlements and the limits as the application uses them from
/// a validation.
///
/// [`open_license_file`]: crate::open_license_file
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct LicenseFileContents {
    /// The lifetime and the scope of the file.
    pub meta: LicenseFileMeta,

    /// The license as it was at check-out.
    pub license: LicenseFileLicense,

    /// The limits of the license.
    pub limits: Limits,

    /// The entitlements of the license.
    pub entitlements: Vec<Entitlement>,

    /// The heartbeat settings of the policy.
    pub heartbeat: HeartbeatSettings,

    /// The process settings of the policy. They are `None` in a file from an older License API, which does not
    /// write these settings.
    pub process_heartbeat: Option<ProcessHeartbeatSettings>,

    /// The After expiry rule and the grace period of the policy.
    pub expiration: LicenseFileExpiration,
}

/// The lifetime and the scope of a license file.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct LicenseFileMeta {
    /// The time when Seatify issued the file.
    #[serde(rename = "issued", with = "rfc3339")]
    pub issued_at: OffsetDateTime,

    /// The time when the file expires. This is not the expiry date of the license.
    #[serde(rename = "expiry", with = "rfc3339")]
    pub expires_at: OffsetDateTime,

    /// The lifetime of the file.
    #[serde(deserialize_with = "lifetime")]
    pub ttl: Duration,

    /// The device of the file. It is `None` when the file is valid on every device of the license.
    pub scope: Option<LicenseFileScope>,
}

/// The device that a file for one device is valid on.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct LicenseFileScope {
    /// The SHA-256 of the fingerprint of the device in lower-case hex.
    pub fingerprint_hash: String,
}

/// The license as it was at check-out. The file never contains the license key.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct LicenseFileLicense {
    /// The ID of the license.
    pub id: String,

    /// The name of the license.
    pub name: Option<String>,

    /// The SHA-256 of the license key in lower-case hex.
    pub key_hash: String,

    /// The expiry date. It is `None` when the license does not expire.
    #[serde(default, with = "rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,

    /// The time of the first claim. It is `None` when the license was never claimed.
    #[serde(default, with = "rfc3339::option")]
    pub activated_at: Option<OffsetDateTime>,

    /// The status at check-out. [`LicenseFileContents::check`] returns the status at the current time.
    pub status: LicenseStatus,

    /// It is `true` when the license had expired at check-out.
    pub expired: bool,

    /// It is `true` for a trial license.
    #[serde(default)]
    pub trial: bool,
}

/// The rules that decide what happens after the expiry date of the license.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct LicenseFileExpiration {
    /// The After expiry rule of the policy.
    pub strategy: ExpirationStrategy,

    /// The time after the expiry date in which the license is still valid. It is `None` when the policy has no
    /// grace period.
    #[serde(
        default,
        rename = "grace_period_seconds",
        deserialize_with = "grace_period"
    )]
    pub grace_period: Option<Duration>,
}

open_enum! {
    /// The After expiry rule of a policy. The rule decides whether an expired license can still be used.
    ///
    /// The SDK handles a rule that it does not know like [`Expire`](Self::Expire).
    ExpirationStrategy {
        /// An expired license cannot be used.
        Expire = "expire",

        /// An expired license can still be used.
        KeepAccess = "keep_access",

        /// An expired license can still be used. The license keeps the releases that came out before it
        /// expired.
        PerpetualFallback = "perpetual_fallback",
    }
}

/// The status of a license that [`LicenseFileContents::check`] worked out from a license file.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LicenseFileCheck {
    /// It is `true` when the application can use the license.
    pub valid: bool,

    /// The status of the license at the time of the check. It is [`LicenseStatus::Active`],
    /// [`LicenseStatus::Grace`] or [`LicenseStatus::Expired`], because Seatify issues no file for a suspended
    /// license.
    pub status: LicenseStatus,

    /// It is `true` when the expiry date and the grace period have passed. An expired license is still valid
    /// when the policy uses Keep access or Perpetual fallback.
    pub expired: bool,

    /// It is [`LicenseReason::Expired`] when `valid` is `false`. It is `None` when `valid` is `true`.
    pub reason: Option<LicenseReason>,

    /// The latest time that the application has seen. Store it, and pass it to the next check.
    pub latest_seen_at: OffsetDateTime,
}

impl LicenseFileContents {
    /// Works out the status of the license at the current time.
    ///
    /// Store `latest_seen_at` of the answer after each check, and pass it to the next check. A clock that is
    /// set back then cannot make an old file valid again. Also store the `signed_at` date of each online answer
    /// when it is later. Pass `None` when the application has stored no time yet. The clock of the device can be
    /// up to five minutes behind.
    ///
    /// Decide on `valid` of the answer. An expired license under the Expire rule is not an error.
    ///
    /// # Errors
    ///
    /// The method returns [`Error::LicenseFileExpired`] when the file has expired, and
    /// [`Error::ClockMovedBack`] when the clock of the device is too early.
    pub fn check(&self, latest_seen_at: Option<OffsetDateTime>) -> Result<LicenseFileCheck, Error> {
        self.check_at(OffsetDateTime::now_utc(), latest_seen_at)
    }

    /// Works out the status of the license as [`check`](Self::check) does, with another clock than the clock of
    /// the device.
    ///
    /// # Errors
    ///
    /// The method returns the same errors as [`check`](Self::check).
    pub fn check_at(
        &self,
        now: OffsetDateTime,
        latest_seen_at: Option<OffsetDateTime>,
    ) -> Result<LicenseFileCheck, Error> {
        let earliest =
            latest_seen_at.map_or(self.meta.issued_at, |seen| seen.max(self.meta.issued_at));
        if earliest - now > MAX_CLOCK_SKEW {
            return Err(Error::ClockMovedBack {
                latest_seen_at: earliest,
            });
        }

        let now = now.max(earliest);
        if now > self.meta.expires_at {
            return Err(Error::LicenseFileExpired {
                expires_at: self.meta.expires_at,
            });
        }

        let grace_period = self.expiration.grace_period.unwrap_or_default();
        let status = match self.license.expires_at {
            None => LicenseStatus::Active,
            Some(expires_at) if now < expires_at => LicenseStatus::Active,
            // An expiry date plus a long grace period can be later than the latest date of the crate `time`.
            Some(expires_at) if now - expires_at < grace_period => LicenseStatus::Grace,
            Some(_) => LicenseStatus::Expired,
        };
        let expired = status == LicenseStatus::Expired;
        let valid = !expired
            || matches!(
                self.expiration.strategy,
                ExpirationStrategy::KeepAccess | ExpirationStrategy::PerpetualFallback
            );

        Ok(LicenseFileCheck {
            valid,
            status,
            expired,
            reason: (!valid).then_some(LicenseReason::Expired),
            latest_seen_at: now,
        })
    }
}

fn lifetime<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    u32::deserialize(deserializer).map(|seconds| Duration::from_secs(seconds.into()))
}

// The API limits a grace period to 64 bits, and every other time to 32 bits.
fn grace_period<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Duration>, D::Error> {
    Ok(Option::<u64>::deserialize(deserializer)?.map(Duration::from_secs))
}

#[cfg(test)]
mod tests;
