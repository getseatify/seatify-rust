use ring::digest::{SHA256, digest};

use crate::{Error, system};

const MAX_HOSTNAME_LENGTH: usize = 191;

/// A device that the License API binds to a license.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Device {
    /// The value that identifies the device. The License API compares the fingerprint as an exact string,
    /// and a different fingerprint is a different device. Use the same value every time. Spaces and line
    /// feeds around the fingerprint are ignored. The License API accepts up to 1024 characters.
    pub fingerprint: String,

    /// The name of the device. The dashboard shows the device by this name. The License API accepts up to
    /// 191 characters.
    pub hostname: Option<String>,
}

impl Device {
    /// Creates a device with your own fingerprint.
    pub fn new(fingerprint: impl Into<String>) -> Self {
        Self {
            fingerprint: fingerprint.into(),
            hostname: None,
        }
    }

    /// Sets the name of the device.
    #[must_use]
    pub fn hostname(mut self, hostname: impl Into<String>) -> Self {
        self.hostname = Some(hostname.into());
        self
    }

    /// Reads the device that the application runs on. A client uses this device when the application sets
    /// no other device. The result has no hostname.
    ///
    /// The fingerprint is the SHA-256 of the hardware ID in lower-case hex. The hardware ID never leaves the
    /// device. Every application that uses a Seatify SDK on one device sends the same fingerprint, so the device
    /// is the same for all products of a vendor.
    ///
    /// - On macOS, the hardware ID is the hardware UUID of the Mac.
    /// - On Windows, it is the `MachineGuid` of the registry.
    /// - On Linux, it is the content of `/etc/machine-id`.
    ///
    /// # Errors
    ///
    /// The call returns [`Error::FingerprintUnavailable`] when the hardware ID cannot be read. A container
    /// often has no machine ID, or all containers of one image have the same one. Use [`Device::new`] with
    /// your own fingerprint for an application that runs in a container.
    pub fn system() -> Result<Self, Error> {
        let hardware_id = system::read_hardware_id().map_err(Error::fingerprint_unavailable)?;

        hardware_fingerprint(&hardware_id).map(Self::new)
    }
}

/// The source of the device that a client sends.
///
/// A [`Device`] is a source, and so is a function that returns the device that the application runs on. The
/// function must return the same fingerprint every time, because a new fingerprint takes another device slot
/// of the license. The client calls the function for each request. The caller of the client method gets an
/// error of the function without a change.
pub trait DeviceSource: Send + Sync {
    /// Returns the device that the application runs on.
    ///
    /// # Errors
    ///
    /// Return [`Error::FingerprintUnavailable`] when the application cannot identify the device.
    fn device(&self) -> Result<Device, Error>;
}

impl DeviceSource for Device {
    fn device(&self) -> Result<Device, Error> {
        Ok(self.clone())
    }
}

impl<F: Fn() -> Result<Device, Error> + Send + Sync> DeviceSource for F {
    fn device(&self) -> Result<Device, Error> {
        self()
    }
}

pub(crate) struct SystemDevice {
    pub(crate) include_hostname: bool,
}

impl DeviceSource for SystemDevice {
    fn device(&self) -> Result<Device, Error> {
        let mut device = Device::system()?;
        if self.include_hostname {
            device.hostname = system::read_hostname().and_then(|name| trim_hostname(&name));
        }

        Ok(device)
    }
}

fn hardware_fingerprint(hardware_id: &str) -> Result<String, Error> {
    match hardware_id.strip_suffix('\n').unwrap_or(hardware_id) {
        "" => Err(Error::fingerprint_unavailable("the hardware ID is empty")),
        // A Linux image has this text until its first start. All devices with the text would share one
        // fingerprint.
        "uninitialized" => Err(Error::fingerprint_unavailable(
            "the machine ID is not initialized",
        )),
        id => Ok(digest(&SHA256, id.as_bytes())
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()),
    }
}

// The License API refuses a longer hostname, and a long name must not make a claim fail.
fn trim_hostname(hostname: &str) -> Option<String> {
    let hostname: String = hostname.trim().chars().take(MAX_HOSTNAME_LENGTH).collect();

    (!hostname.is_empty()).then_some(hostname)
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;
    use crate::vectors::vectors;

    #[derive(Deserialize)]
    struct FingerprintVector {
        hardware_id: String,
        expected: ExpectedFingerprint,
    }

    #[derive(Deserialize)]
    struct ExpectedFingerprint {
        error: Option<String>,
        fingerprint: Option<String>,
    }

    #[test]
    fn shared_fingerprints() {
        for (name, vector) in vectors::<FingerprintVector>("fingerprints") {
            let result = hardware_fingerprint(&vector.hardware_id);

            match vector.expected.error.as_deref() {
                None => assert_eq!(result.ok(), vector.expected.fingerprint, "{name}"),
                Some("fingerprintUnavailable") => assert!(
                    matches!(result, Err(Error::FingerprintUnavailable(_))),
                    "{name}: {result:?}"
                ),
                Some(error) => panic!("The test does not know the error {error} of {name}."),
            }
        }
    }

    #[test]
    fn a_hostname_is_trimmed_and_cut() {
        let long = "é".repeat(200);
        let cut = "é".repeat(191);
        let cases = [
            ("studio-mac\n", Some("studio-mac")),
            ("  \n", None),
            ("", None),
            (long.as_str(), Some(cut.as_str())),
        ];

        for (hostname, expected) in cases {
            assert_eq!(trim_hostname(hostname).as_deref(), expected, "{hostname:?}");
        }
    }

    // A container has no hardware ID, so the test accepts both results.
    #[test]
    fn the_system_device_has_a_stable_fingerprint_and_no_hostname() {
        let device = match Device::system() {
            Err(Error::FingerprintUnavailable(cause)) => {
                eprintln!("This device has no hardware ID: {cause}");
                return;
            }
            result => result.unwrap(),
        };

        assert_eq!(device, Device::system().unwrap());
        assert_eq!(device.hostname, None);
        assert_eq!(device.fingerprint.len(), 64);
        assert!(
            device
                .fingerprint
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        );

        let with_hostname = SystemDevice {
            include_hostname: true,
        }
        .device()
        .unwrap();
        assert_eq!(with_hostname.fingerprint, device.fingerprint);
        assert_eq!(
            with_hostname.hostname,
            system::read_hostname().and_then(|name| trim_hostname(&name))
        );
        assert!(with_hostname.hostname.is_some());
    }
}
