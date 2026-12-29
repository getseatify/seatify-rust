use std::{collections::HashMap, fmt};

use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    digest::{SHA256, digest},
};
use serde::Deserialize;

use crate::{
    DeviceSource, Error, LicenseFileContents, device::SystemDevice, signing_keys::SigningKeys,
};

/// The algorithm of the license files of a policy.
///
/// The policy sets the algorithm of the license files. Use the same algorithm in the application. A file that
/// names another algorithm is not valid, because the algorithm must never come from the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LicenseFileAlgorithm {
    /// The policy encrypts license files.
    Encrypted,

    /// The policy does not encrypt license files.
    Plain,
}

/// The request of [`open_license_file`].
#[must_use]
pub struct OpenLicenseFileRequest {
    license_file: String,
    license_key: String,
    algorithm: LicenseFileAlgorithm,
    signing_keys: HashMap<String, String>,
    device: Box<dyn DeviceSource>,
}

impl OpenLicenseFileRequest {
    /// Creates a request for a license file, the stored license key and the algorithm of the policy.
    ///
    /// Pass the license file as the check-out returned it. Spaces around the license key and its case are
    /// ignored.
    pub fn new(
        license_file: impl Into<String>,
        license_key: impl Into<String>,
        algorithm: LicenseFileAlgorithm,
    ) -> Self {
        Self {
            license_file: license_file.into(),
            license_key: license_key.into(),
            algorithm,
            signing_keys: HashMap::new(),
            device: Box::new(SystemDevice {
                include_hostname: false,
            }),
        }
    }

    /// Adds an embedded public key, which is an Ed25519 key in Base64. Call the method for each embedded
    /// key, because a license file keeps the signature of the old key after a rotation.
    pub fn signing_key(mut self, key_id: impl Into<String>, public_key: impl Into<String>) -> Self {
        self.signing_keys.insert(key_id.into(), public_key.into());
        self
    }

    /// Sets the device that the application runs on. The default is the device of [`Device::system`]. Use
    /// the same device as in the [`LicenseClient`].
    ///
    /// [`Device::system`]: crate::Device::system
    /// [`LicenseClient`]: crate::LicenseClient
    pub fn device(mut self, device: impl DeviceSource + 'static) -> Self {
        self.device = Box::new(device);
        self
    }
}

impl fmt::Debug for OpenLicenseFileRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpenLicenseFileRequest")
            .field("algorithm", &self.algorithm)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct Envelope {
    enc: String,
    sig: String,
    alg: String,
    kid: String,
}

/// Verifies a license file and returns its contents. The file comes from [`LicenseClient::check_out`] or from
/// the Seatify dashboard. Opening a file needs no network, no [`LicenseClient`] and no Tokio runtime.
///
/// The function checks the signature of the file with the embedded key that the file names. It decrypts an
/// encrypted file, and it checks that the file is for this license key. A file for one device must also be for
/// this device. The function reads the device only for such a file.
///
/// Call [`LicenseFileContents::check`] before the application uses the contents, because an expired file also
/// opens.
///
/// ```no_run
/// # fn check(license_file: &str, license_key: &str) -> Result<(), seatify::Error> {
/// use seatify::{LicenseFileAlgorithm, OpenLicenseFileRequest, open_license_file};
///
/// let contents = open_license_file(
///     OpenLicenseFileRequest::new(license_file, license_key, LicenseFileAlgorithm::Encrypted)
///         .signing_key("<key id>", "<public key in Base64>"),
/// )?;
///
/// let check = contents.check(None)?;
/// if check.valid {
///     println!("The license can be used without a network.");
/// }
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// The function returns [`Error::InvalidLicenseFile`] when a check fails, [`Error::InvalidSigningKey`] when an
/// embedded key is not a Base64 Ed25519 public key, or the error of the device.
///
/// [`LicenseClient::check_out`]: crate::LicenseClient::check_out
/// [`LicenseClient`]: crate::LicenseClient
pub fn open_license_file(request: OpenLicenseFileRequest) -> Result<LicenseFileContents, Error> {
    let signing_keys = SigningKeys::new(request.signing_keys)?;

    open(
        &request.license_file,
        &request.license_key,
        request.algorithm,
        &signing_keys,
        &*request.device,
    )
}

pub(crate) fn open(
    license_file: &str,
    license_key: &str,
    algorithm: LicenseFileAlgorithm,
    signing_keys: &SigningKeys,
    device: &dyn DeviceSource,
) -> Result<LicenseFileContents, Error> {
    let license_key = license_key.trim().to_uppercase();
    // The License API ignores spaces around a fingerprint before it hashes the fingerprint.
    let read_fingerprint_hash = || {
        let device = device.device()?;
        Ok::<_, Error>(sha256_hex(device.fingerprint.trim()))
    };

    let envelope = read_envelope(license_file).ok_or(Error::InvalidLicenseFile)?;
    let algorithm_name = match algorithm {
        LicenseFileAlgorithm::Encrypted => "aes-256-gcm+ed25519",
        LicenseFileAlgorithm::Plain => "base64+ed25519",
    };
    if envelope.alg != algorithm_name {
        return Err(Error::InvalidLicenseFile);
    }

    let signature = STANDARD
        .decode(&envelope.sig)
        .map_err(|_| Error::InvalidLicenseFile)?;
    let message = format!("license/{}", envelope.enc);
    if !signing_keys.verify(&envelope.kid, message.as_bytes(), &signature) {
        return Err(Error::InvalidLicenseFile);
    }

    // The scope of an encrypted file is inside the ciphertext, so the key of a file for the whole license is
    // tried first. AES-GCM refuses a wrong key, and the device is read only for a file for one device.
    let (content, device_key_hash) = match algorithm {
        LicenseFileAlgorithm::Plain => (STANDARD.decode(&envelope.enc).ok(), None),
        LicenseFileAlgorithm::Encrypted => match decrypt(&envelope.enc, &license_key) {
            Some(content) => (Some(content), None),
            None => {
                let hash = read_fingerprint_hash()?;
                let content = decrypt(&envelope.enc, &format!("{license_key}{hash}"));
                (content, Some(hash))
            }
        },
    };
    let contents: LicenseFileContents = content
        .and_then(|content| serde_json::from_slice(&content).ok())
        .ok_or(Error::InvalidLicenseFile)?;

    if contents.license.key_hash != sha256_hex(&license_key) {
        return Err(Error::InvalidLicenseFile);
    }

    let is_for_this_device = match (&contents.meta.scope, device_key_hash) {
        (None, device_key_hash) => device_key_hash.is_none(),
        (Some(scope), Some(hash)) => scope.fingerprint_hash == hash,
        (Some(scope), None) => scope.fingerprint_hash == read_fingerprint_hash()?,
    };
    if !is_for_this_device {
        return Err(Error::InvalidLicenseFile);
    }

    Ok(contents)
}

fn read_envelope(license_file: &str) -> Option<Envelope> {
    let encoded: String = license_file
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("-----"))
        .collect();

    serde_json::from_slice(&STANDARD.decode(encoded).ok()?).ok()
}

fn decrypt(encoded: &str, key_material: &str) -> Option<Vec<u8>> {
    let parts: Vec<_> = encoded
        .split('.')
        .map(|part| STANDARD.decode(part).ok())
        .collect::<Option<_>>()?;
    let [ciphertext, nonce, tag] = parts.as_slice() else {
        return None;
    };

    let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
    let key = digest(&SHA256, key_material.as_bytes());
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key.as_ref()).ok()?);
    let mut content = [ciphertext.as_slice(), tag].concat();
    let length = key
        .open_in_place(nonce, Aad::empty(), &mut content)
        .ok()?
        .len();
    content.truncate(length);

    Some(content)
}

pub(crate) fn sha256_hex(text: &str) -> String {
    digest(&SHA256, text.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests;
