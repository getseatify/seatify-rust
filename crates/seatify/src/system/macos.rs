use std::{ffi::CStr, io, ptr, time::Duration};

use core_foundation::{array::CFArray, base::TCFType, string::CFString};
use core_foundation_sys::locale::CFLocaleCopyPreferredLanguages;
use system_configuration_sys::dynamic_store_copy_specific::SCDynamicStoreCopyComputerName;

pub(crate) const PLATFORM: &str = "darwin";

// The kernel answers this call with the IOPlatformUUID of the I/O Registry.
pub(crate) fn read_hardware_id() -> io::Result<String> {
    let mut id = [0_u8; 16];
    let timeout = libc::timespec {
        tv_sec: 1,
        tv_nsec: 0,
    };

    // SAFETY: The function writes the 16 bytes of a UUID into the buffer.
    if unsafe { libc::gethostuuid(id.as_mut_ptr(), &timeout) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if id == [0; 16] {
        return Ok(String::new());
    }

    let hex: String = id.iter().map(|byte| format!("{byte:02X}")).collect();
    Ok([
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ]
    .join("-"))
}

pub(crate) fn read_hostname() -> Option<String> {
    // SAFETY: Both arguments can be null. The caller owns the result, which is null after a failure.
    unsafe {
        let name = SCDynamicStoreCopyComputerName(ptr::null(), ptr::null_mut());
        (!name.is_null()).then(|| CFString::wrap_under_create_rule(name).to_string())
    }
}

pub(crate) fn read_platform_version() -> Option<String> {
    read_system_text(c"kern.osproductversion")
}

// An Intel build under Rosetta must send the architecture of the Mac. Otherwise, an Intel build and an
// Apple silicon build on one Mac would keep changing the stored value.
pub(crate) fn read_architecture() -> Option<String> {
    let is_arm = read_system_value(c"hw.optional.arm64").is_some_and(|value| value == [1, 0, 0, 0]);

    Some(if is_arm { "arm64" } else { "amd64" }.to_owned())
}

// The type `Instant` of the standard library does not count while a Mac sleeps.
pub(crate) fn read_uptime() -> Duration {
    let mut uptime = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };

    // SAFETY: The function writes one value into the reference.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut uptime) };

    Duration::new(uptime.tv_sec as u64, uptime.tv_nsec as u32)
}

pub(crate) fn read_model() -> Option<String> {
    read_system_text(c"hw.model")
}

pub(crate) fn read_locale() -> Option<String> {
    // SAFETY: The caller owns the result, which is an array of strings.
    let languages: CFArray<CFString> = unsafe {
        let languages = CFLocaleCopyPreferredLanguages();
        if languages.is_null() {
            return None;
        }
        CFArray::wrap_under_create_rule(languages)
    };

    languages.get(0).map(|language| language.to_string())
}

fn read_system_text(name: &CStr) -> Option<String> {
    let value = read_system_value(name)?;

    CStr::from_bytes_until_nul(&value)
        .ok()?
        .to_str()
        .ok()
        .map(str::to_owned)
}

fn read_system_value(name: &CStr) -> Option<Vec<u8>> {
    let mut value = vec![0_u8; 256];
    let mut length = value.len();

    // SAFETY: The function writes at most `length` bytes into the buffer and then sets the real length.
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            &mut length,
            ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }

    value.truncate(length);
    Some(value)
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    fn run(program: &str, arguments: &[&str]) -> String {
        let output = Command::new(program).args(arguments).output().unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    #[test]
    fn the_hardware_id_is_the_platform_uuid_of_the_io_registry() {
        let registry = run("/usr/sbin/ioreg", &["-rd1", "-c", "IOPlatformExpertDevice"]);
        let (_, rest) = registry.split_once(r#""IOPlatformUUID" = ""#).unwrap();
        let (uuid, _) = rest.split_once('"').unwrap();

        // The test does not print the ID, because the log of a test can be public.
        assert!(
            read_hardware_id().unwrap() == uuid,
            "The hardware ID is another ID."
        );
    }

    #[test]
    fn the_mac_reports_its_own_values() {
        let sysctl = "/usr/sbin/sysctl";
        let is_arm = run(sysctl, &["-in", "hw.optional.arm64"]) == "1";

        assert_eq!(
            read_platform_version().unwrap(),
            run("/usr/bin/sw_vers", &["-productVersion"])
        );
        assert_eq!(
            read_architecture().unwrap(),
            if is_arm { "arm64" } else { "amd64" }
        );
        assert_eq!(read_model().unwrap(), run(sysctl, &["-n", "hw.model"]));
    }

    #[test]
    fn the_hostname_is_the_computer_name() {
        let name = run("/usr/sbin/scutil", &["--get", "ComputerName"]);
        assert!(
            read_hostname().unwrap() == name,
            "The hostname is another name."
        );
    }

    #[test]
    fn the_locale_is_the_first_preferred_language() {
        let languages = run("/usr/bin/defaults", &["read", "-g", "AppleLanguages"]);
        let first = languages
            .split(|character: char| character.is_whitespace() || "(),\"".contains(character))
            .find(|language| !language.is_empty());

        // A new account has no list, and the system then answers with its own language.
        match first {
            Some(language) => assert_eq!(read_locale().unwrap(), language),
            None => assert!(read_locale().is_some()),
        }
    }
}
