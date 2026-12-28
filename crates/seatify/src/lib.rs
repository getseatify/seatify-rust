//! The [Seatify](https://seatify.dev) SDK for Rust.
//!
//! A [`LicenseManager`] activates a license, stores it on the device and shows its state. It also works without a
//! network when the policy allows license files.
//!
//! ```no_run
//! # async fn run() -> Result<(), seatify::Error> {
//! use seatify::{ActivateRequest, LicenseFileAlgorithm, LicenseManager};
//!
//! let manager = LicenseManager::builder("<product id>", "<publishable key>")
//!     .signing_key("<key id>", "<public key in Base64>")
//!     .license_file_algorithm(LicenseFileAlgorithm::Encrypted)
//!     .app_version(env!("CARGO_PKG_VERSION"))
//!     .build()?;
//!
//! manager.start().await;
//! if !manager.state().grants_access() {
//!     manager.activate(ActivateRequest::new("<license key>")).await?;
//! }
//! # Ok(())
//! # }
//! ```
//!
//! A [`LicenseClient`] sends single requests to the License API, and [`open_license_file`] checks a license file
//! without a network. A [`DistributionClient`] checks for updates and verifies a downloaded file. Every answer is
//! verified against the signing keys that the application embeds.
//!
//! The requests need a [Tokio](https://tokio.rs) runtime. Tauri already runs one. A request ends when its
//! future is dropped.

mod api_client;
mod call_signal;
mod clock;
mod details;
mod device;
mod distribution_client;
mod error;
mod file_store;
mod http_transport;
mod license_check;
mod license_client;
mod license_file;
mod license_file_contents;
mod license_manager;
mod license_reason;
mod license_requests;
mod license_state;
mod license_store;
mod license_user;
mod open_enum;
mod ping;
mod random;
mod response_verifier;
mod signing_keys;
mod stored_license;
mod system;
#[cfg(test)]
mod test_license_file;
#[cfg(test)]
mod test_server;
mod transport;
mod update_check;
#[cfg(test)]
mod vectors;

pub use device::{Device, DeviceSource};
pub use distribution_client::{DistributionClient, DistributionClientBuilder};
pub use error::Error;
pub use http_transport::HttpTransport;
pub use license_check::{
    DeviceBinding, Entitlement, HeartbeatSettings, License, LicenseCheck, LicenseStatus, Limits,
    ProcessBinding, ProcessHeartbeatSettings,
};
pub use license_client::{LicenseClient, LicenseClientBuilder};
pub use license_file::{LicenseFileAlgorithm, OpenLicenseFileRequest, open_license_file};
pub use license_file_contents::{
    ExpirationStrategy, LicenseFileCheck, LicenseFileContents, LicenseFileExpiration,
    LicenseFileLicense, LicenseFileMeta, LicenseFileScope,
};
pub use license_manager::{
    ActivateRequest, ImportLicenseRequest, LicenseManager, LicenseManagerBuilder,
    ManagedTrialRequest,
};
pub use license_reason::LicenseReason;
pub use license_requests::{
    ClaimRequest, LicenseCheckOut, LicenseRelease, LicenseRequest, ProcessExit, ProcessRequest,
    StartTrialRequest, TrialStart,
};
pub use license_state::{LicenseState, ManagedLicense, StateUpdates};
pub use license_store::{LicenseStore, StoreError};
pub use license_user::LicenseUser;
pub use ping::{Ping, Product};
pub use transport::{Transport, TransportError, TransportFuture};
pub use update_check::{
    Architecture, Artifact, Platform, ReleaseChannel, Update, UpdateCheck, UpdateRequest,
};

pub use http;
pub use time;

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
