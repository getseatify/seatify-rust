use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use time::{OffsetDateTime, serde::rfc3339};

use crate::{
    Entitlement, Error, LicenseCheck, LicenseFileContents, LicenseReason, LicenseStatus,
    LicenseStore, LicenseUser, Limits, ManagedLicense, StoreError,
};

const STORED_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub(crate) struct StoredLicense {
    version: u32,
    pub(crate) license_key: String,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) user: Option<LicenseUser>,

    #[serde(with = "rfc3339")]
    pub(crate) latest_seen_at: OffsetDateTime,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) license_file: Option<String>,

    // A license file has the heartbeat settings and the process settings of the policy, and they replace the
    // stored intervals. The manager still stores the intervals, because a file from an older License API has no
    // process settings. A validation can also show new settings before the check-out of a new file succeeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) heartbeat_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) process_heartbeat_seconds: Option<u64>,

    // The License API refuses the release of a trial license, so the manager must know a trial without a request.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) trial: bool,

    // A start without a network shows the last refusal again. A refusal only denies access, so a changed file
    // cannot grant access through it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) refusal: Option<StoredRefusal>,

    // A newer version of the SDK can store fields that this version does not know. A save keeps them.
    #[serde(flatten)]
    unknown_fields: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub(crate) struct StoredRefusal {
    pub(crate) reason: LicenseReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) license: Option<RefusedLicense>,
}

// The license key and the user of a refused license are those of the stored license.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub(crate) struct RefusedLicense {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    status: LicenseStatus,
    expired: bool,
    #[serde(
        default,
        with = "rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    expires_at: Option<OffsetDateTime>,
    entitlements: Vec<Entitlement>,
    limits: Limits,
    #[serde(with = "rfc3339")]
    verified_at: OffsetDateTime,
}

impl StoredLicense {
    pub(crate) fn new(
        license_key: String,
        user: Option<LicenseUser>,
        latest_seen_at: OffsetDateTime,
    ) -> Self {
        Self {
            version: STORED_VERSION,
            license_key,
            user,
            latest_seen_at,
            license_file: None,
            heartbeat_seconds: None,
            process_heartbeat_seconds: None,
            trial: false,
            refusal: None,
            unknown_fields: Map::new(),
        }
    }

    /// The result is `true` when the answer changed a setting. An answer without a license has no settings.
    pub(crate) fn apply_settings(&mut self, check: &LicenseCheck) -> bool {
        let Some(license) = &check.license else {
            return false;
        };

        let heartbeat = check
            .heartbeat
            .as_ref()
            .filter(|settings| settings.required);
        let processes = check
            .process_heartbeat
            .as_ref()
            .filter(|settings| settings.tracked);
        let settings = (
            license.trial,
            heartbeat.map(|settings| settings.interval.unwrap_or_default().as_secs()),
            processes.map(|settings| settings.interval.unwrap_or_default().as_secs()),
        );
        let has_changed = settings
            != (
                self.trial,
                self.heartbeat_seconds,
                self.process_heartbeat_seconds,
            );
        (
            self.trial,
            self.heartbeat_seconds,
            self.process_heartbeat_seconds,
        ) = settings;

        has_changed
    }

    // Seatify signs the license file, so the file decides whether a lease is needed. A file that needs no lease
    // keeps the stored intervals, because a validation can already have shown new settings.
    pub(crate) fn apply_file_settings(&mut self, contents: &LicenseFileContents) {
        self.trial = contents.license.trial;
        if contents.heartbeat.required {
            let interval = contents.heartbeat.interval.unwrap_or_default();
            self.heartbeat_seconds = Some(interval.as_secs());
        }
        if let Some(processes) = &contents.process_heartbeat
            && processes.tracked
        {
            let interval = processes.interval.unwrap_or_default();
            self.process_heartbeat_seconds = Some(interval.as_secs());
        }
    }
}

impl RefusedLicense {
    pub(crate) fn into_managed(self, stored: &StoredLicense) -> ManagedLicense {
        ManagedLicense {
            license_key: stored.license_key.clone(),
            user: stored.user.clone(),
            id: self.id,
            name: self.name,
            status: self.status,
            expired: self.expired,
            expires_at: self.expires_at,
            entitlements: self.entitlements,
            limits: self.limits,
            verified_at: self.verified_at,
            license_file_expires_at: None,
        }
    }
}

impl From<ManagedLicense> for RefusedLicense {
    fn from(license: ManagedLicense) -> Self {
        Self {
            id: license.id,
            name: license.name,
            status: license.status,
            expired: license.expired,
            expires_at: license.expires_at,
            entitlements: license.entitlements,
            limits: license.limits,
            verified_at: license.verified_at,
        }
    }
}

// The caller of a method decides whether a value is stored, so the store itself keeps no state.
#[derive(Clone)]
pub(crate) struct StoredLicenses(pub(crate) Arc<dyn LicenseStore>);

impl StoredLicenses {
    pub(crate) async fn load(&self) -> Result<Option<StoredLicense>, Error> {
        self.run(|store| store.load()?.map(|value| parse_license(&value)).transpose())
            .await
    }

    pub(crate) async fn save(&self, license: &StoredLicense) -> Result<(), Error> {
        let license = license.clone();
        self.run(move |store| store.save(&serde_json::to_vec(&license)?))
            .await
    }

    pub(crate) async fn delete(&self) -> Result<(), Error> {
        self.run(|store| store.delete()).await
    }

    async fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&dyn LicenseStore) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, Error> {
        let store = self.0.clone();
        tokio::task::spawn_blocking(move || operation(&*store))
            .await
            .map_err(StoreError::from)
            .flatten()
            .map_err(|cause| Error::StorageUnavailable(cause.into()))
    }
}

fn parse_license(value: &[u8]) -> Result<StoredLicense, StoreError> {
    let license: StoredLicense = serde_json::from_slice(value)?;
    // A newer version of the SDK raises the version only for a change that this version must not read.
    if license.version != STORED_VERSION {
        return Err(format!(
            "the stored license has the unknown version {}",
            license.version
        )
        .into());
    }
    if license.license_key.is_empty() {
        return Err("the stored license has no license key".into());
    }

    Ok(license)
}

#[cfg(test)]
mod tests;
