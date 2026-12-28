use seatify::{
    Entitlement, LicenseReason, LicenseState, LicenseStatus, LicenseUser, ManagedLicense,
    time::OffsetDateTime,
};
use serde::{Deserialize, Serialize};

use crate::window_error::WindowError;

/// The state in a window. It never has the license key or the user, because a script in the window could read them.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowState {
    #[serde(flatten)]
    kind: Kind,
    grants_access: bool,
}

#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Kind {
    Loading,
    Unlicensed,
    Licensed {
        license: WindowLicense,
    },
    Trial {
        license: WindowLicense,
    },
    TrialEnded {
        license: WindowLicense,
    },
    Refused {
        reason: LicenseReason,
        license: Option<WindowLicense>,
    },
    Unverified {
        error: WindowError,
    },
    StorageUnavailable {
        error: WindowError,
    },
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WindowLicense {
    id: String,
    name: Option<String>,
    status: LicenseStatus,
    expired: bool,
    #[serde(with = "seatify::time::serde::rfc3339::option")]
    expires_at: Option<OffsetDateTime>,
    entitlements: Vec<Entitlement>,
    limits: WindowLimits,
    #[serde(with = "seatify::time::serde::rfc3339")]
    verified_at: OffsetDateTime,
    #[serde(with = "seatify::time::serde::rfc3339::option")]
    license_file_expires_at: Option<OffsetDateTime>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WindowLimits {
    max_devices: Option<u32>,
    max_seats: Option<u32>,
    max_processes: Option<u32>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowUser {
    external_ref: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowStoredLicense {
    pub license_key: String,
    pub user: Option<WindowUser>,
}

impl From<&LicenseState> for WindowState {
    fn from(state: &LicenseState) -> Self {
        let kind = match state {
            LicenseState::Loading => Kind::Loading,
            LicenseState::Licensed(license) => Kind::Licensed {
                license: license.into(),
            },
            LicenseState::Trial(license) => Kind::Trial {
                license: license.into(),
            },
            LicenseState::TrialEnded(license) => Kind::TrialEnded {
                license: license.into(),
            },
            LicenseState::Refused { reason, license } => Kind::Refused {
                reason: reason.clone(),
                license: license.as_ref().map(Into::into),
            },
            LicenseState::Unverified(error) => Kind::Unverified {
                error: error.into(),
            },
            LicenseState::StorageUnavailable(error) => Kind::StorageUnavailable {
                error: error.into(),
            },
            // An app handles a state that it does not know like this one.
            _ => Kind::Unlicensed,
        };

        Self {
            kind,
            grants_access: state.grants_access(),
        }
    }
}

impl From<&ManagedLicense> for WindowLicense {
    fn from(license: &ManagedLicense) -> Self {
        Self {
            id: license.id.clone(),
            name: license.name.clone(),
            status: license.status.clone(),
            expired: license.expired,
            expires_at: license.expires_at,
            entitlements: license.entitlements.clone(),
            limits: WindowLimits {
                max_devices: license.limits.max_devices,
                max_seats: license.limits.max_seats,
                max_processes: license.limits.max_processes,
            },
            verified_at: license.verified_at,
            license_file_expires_at: license.license_file_expires_at,
        }
    }
}

impl From<WindowUser> for LicenseUser {
    fn from(user: WindowUser) -> Self {
        let mut result = Self::new(user.external_ref);
        result.email = user.email;
        result.first_name = user.first_name;
        result.last_name = user.last_name;
        result
    }
}

impl From<LicenseUser> for WindowUser {
    fn from(user: LicenseUser) -> Self {
        Self {
            external_ref: user.external_ref,
            email: user.email,
            first_name: user.first_name,
            last_name: user.last_name,
        }
    }
}
