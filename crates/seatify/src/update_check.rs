use serde::Deserialize;
use time::{OffsetDateTime, serde::rfc3339};

use crate::{Device, LicenseReason, open_enum::open_enum};

/// The request of [`DistributionClient::check_for_update`].
///
/// [`DistributionClient::check_for_update`]: crate::DistributionClient::check_for_update
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct UpdateRequest {
    /// The semantic version that the application runs, such as "1.1.0" or "1.2.0-beta.1", without the prefix
    /// "v".
    pub version: String,

    /// The license key of the user. A licensed product requires a key. The client removes spaces around the key
    /// and changes it to upper case.
    pub license_key: Option<String>,

    /// The device that the application claims the license with. The activity of the license then shows the
    /// device when the device has an active binding on the license. The device never changes the answer.
    ///
    /// The client does not read the device itself. It sends only the fingerprint, and it sends the fingerprint
    /// only with a license key. A fingerprint with characters other than printable ASCII is not sent.
    pub device: Option<Device>,

    /// The channel that the check uses. The check covers this channel and every more stable channel. The default
    /// is the channel of `version`.
    pub channel: Option<ReleaseChannel>,

    /// A major version, such as "2", or a major and minor version, such as "2.1". The check then offers only
    /// versions on this line.
    pub constraint: Option<String>,

    /// The platform of the file. The default is the platform of the running build.
    pub platform: Option<Platform>,

    /// The architecture of the file. The default is the architecture of the running build. An Intel build that
    /// runs on Apple silicon therefore gets a file for Intel.
    pub arch: Option<Architecture>,

    /// It is `true` when the check matches files of every platform and architecture. The client then ignores
    /// `platform` and `arch`.
    pub any_platform: bool,

    /// The type of the file, such as "dmg" or "tar.gz".
    pub filetype: Option<String>,
}

impl UpdateRequest {
    /// Creates a request for the version that the application runs. Most applications pass
    /// `env!("CARGO_PKG_VERSION")`.
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            license_key: None,
            device: None,
            channel: None,
            constraint: None,
            platform: None,
            arch: None,
            any_platform: false,
            filetype: None,
        }
    }

    /// Sets the license key of the user.
    #[must_use]
    pub fn license_key(mut self, license_key: impl Into<String>) -> Self {
        self.license_key = Some(license_key.into());
        self
    }

    /// Sets the device that the application claims the license with, such as the device of
    /// [`Device::system`].
    #[must_use]
    pub fn device(mut self, device: Device) -> Self {
        self.device = Some(device);
        self
    }

    /// Sets the channel that the check uses.
    #[must_use]
    pub fn channel(mut self, channel: ReleaseChannel) -> Self {
        self.channel = Some(channel);
        self
    }

    /// Sets the version line, such as "2" or "2.1".
    #[must_use]
    pub fn constraint(mut self, constraint: impl Into<String>) -> Self {
        self.constraint = Some(constraint.into());
        self
    }

    /// Sets the platform of the file.
    #[must_use]
    pub fn platform(mut self, platform: Platform) -> Self {
        self.platform = Some(platform);
        self
    }

    /// Sets the architecture of the file.
    #[must_use]
    pub fn arch(mut self, arch: Architecture) -> Self {
        self.arch = Some(arch);
        self
    }

    /// Matches files of every platform and architecture. Use it for a file that has no platform.
    #[must_use]
    pub fn any_platform(mut self) -> Self {
        self.any_platform = true;
        self
    }

    /// Sets the type of the file. Use it when a release has several files for one platform and architecture.
    #[must_use]
    pub fn filetype(mut self, filetype: impl Into<String>) -> Self {
        self.filetype = Some(filetype.into());
        self
    }
}

/// The answer of [`DistributionClient::check_for_update`].
///
/// Decide on `valid` first. When `valid` is `true` and `update` is `None`, the application runs the newest
/// version.
///
/// [`DistributionClient::check_for_update`]: crate::DistributionClient::check_for_update
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct UpdateCheck {
    /// It is `false` when the license is refused. It is `true` when there is no update.
    pub valid: bool,

    /// The cause when `valid` is `false`: [`LicenseReason::ProductMismatch`], [`LicenseReason::Suspended`] or
    /// [`LicenseReason::Expired`]. It is `None` when `valid` is `true`.
    pub reason: Option<LicenseReason>,

    /// The version that the check sent.
    pub current: String,

    /// The release to install. It is `None` when no release has a higher version, or when `valid` is `false`.
    pub update: Option<Update>,

    /// The date on which the Distribution API signed the answer.
    pub signed_at: OffsetDateTime,
}

/// The release that an [`UpdateCheck`] offers.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct Update {
    /// The ID of the release.
    pub id: String,

    /// The version to install.
    pub version: String,

    /// The channel of the release.
    pub channel: ReleaseChannel,

    /// The name of the release.
    pub name: Option<String>,

    /// The release notes. The application can show them to the user.
    pub notes: Option<String>,

    /// The time when the release was first published.
    #[serde(with = "rfc3339")]
    pub published_at: OffsetDateTime,

    /// The files of the release whose upload has finished.
    pub artifacts: Vec<Artifact>,

    /// The file for the platform, the architecture and the file type of the check. It is `None` when no single
    /// file matches. Then choose a file from `artifacts`.
    pub artifact: Option<Artifact>,
}

/// A file of a release.
///
/// Download the file from `url`. Check the downloaded file with [`DistributionClient::verify`] before the
/// application installs it.
///
/// [`DistributionClient::verify`]: crate::DistributionClient::verify
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct Artifact {
    /// The ID of the file.
    pub id: String,

    /// The name of the file.
    pub filename: String,

    /// The file type from the extension of the filename, such as "dmg" or "tar.gz". It is `None` when the
    /// filename has no extension.
    pub filetype: Option<String>,

    /// The platform of the file.
    pub platform: Option<Platform>,

    /// The architecture of the file.
    pub arch: Option<Architecture>,

    /// The content type of the file.
    pub content_type: String,

    /// The size of the file in bytes.
    pub size: u64,

    /// The SHA-256 of the file in lower-case hex.
    pub sha256: String,

    /// The Ed25519 signature of the file in Base64.
    pub signature: String,

    /// The ID of the signing key that made `signature`.
    pub signing_key_id: String,

    /// The signature for an update framework, such as the signature of the Tauri updater. It is `None` when the
    /// file has none. Seatify does not check this signature.
    pub vendor_signature: Option<String>,

    /// The download address of the file. The Distribution API answers it with a redirect to a signed link. For a
    /// licensed product, send the license key in the header `Seatify-License-Key`. To show the device in the
    /// activity of the license, also send its fingerprint in the header `Seatify-Device-Fingerprint`.
    pub url: String,
}

open_enum! {
    /// The channel of a release.
    ///
    /// An update check covers its channel and every more stable channel. The channel [`Dev`](Self::Dev) contains
    /// only dev releases.
    ReleaseChannel {
        /// Releases without a pre-release part, such as 2.1.0.
        Stable = "stable",

        /// Release candidates, such as 2.1.0-rc.1.
        Rc = "rc",

        /// Beta releases, such as 2.1.0-beta.1.
        Beta = "beta",

        /// Alpha releases, such as 2.1.0-alpha.1.
        Alpha = "alpha",

        /// Every other pre-release, such as 2.1.0-nightly.5.
        Dev = "dev",
    }
}

open_enum! {
    /// The platform of an [`Artifact`].
    Platform {
        /// macOS.
        Darwin = "darwin",

        /// Windows.
        Windows = "windows",

        /// Linux.
        Linux = "linux",

        /// iOS.
        Ios = "ios",

        /// Android.
        Android = "android",

        /// FreeBSD.
        FreeBsd = "freebsd",
    }
}

open_enum! {
    /// The architecture of an [`Artifact`].
    Architecture {
        /// The 64-bit architecture of Intel and AMD.
        Amd64 = "amd64",

        /// The 64-bit architecture of ARM.
        Arm64 = "arm64",

        /// The 32-bit architecture of Intel and AMD.
        X86 = "x86",

        /// The 32-bit architecture of ARM.
        Arm = "arm",

        /// A build that runs on more than one architecture, such as a universal macOS application.
        Universal = "universal",
    }
}
