use std::time::Duration;

use windows_registry::LOCAL_MACHINE;
use windows_sys::{
    Wdk::System::SystemServices::RtlGetVersion,
    Win32::{
        Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME},
        System::SystemInformation::{
            ComputerNamePhysicalDnsHostname, GetComputerNameExW, GetTickCount64, OSVERSIONINFOW,
        },
    },
};

pub(crate) const PLATFORM: &str = "windows";

pub(crate) fn read_hardware_id() -> windows_registry::Result<String> {
    read_registry_text(r"SOFTWARE\Microsoft\Cryptography", "MachineGuid")
}

pub(crate) fn read_hostname() -> Option<String> {
    let mut name = [0; 256];
    let mut length = name.len() as u32;

    // SAFETY: The function writes at most `length` characters into the buffer.
    let result = unsafe {
        GetComputerNameExW(
            ComputerNamePhysicalDnsHostname,
            name.as_mut_ptr(),
            &mut length,
        )
    };

    (result != 0).then(|| text(&name))
}

pub(crate) fn read_platform_version() -> Option<String> {
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };

    // SAFETY: The value has its own size, as the function requires.
    let status = unsafe { RtlGetVersion(&mut version) };

    (status == 0).then(|| {
        format!(
            "{}.{}.{}",
            version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber
        )
    })
}

// Windows tells an x64 build on an ARM device that the processor is x64. The registry has the architecture of
// the device.
pub(crate) fn read_architecture() -> Option<String> {
    read_registry_text(
        r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        "PROCESSOR_ARCHITECTURE",
    )
    .ok()
    .map(|architecture| architecture.to_lowercase())
}

// The tick count also counts while the device sleeps.
pub(crate) fn read_uptime() -> Duration {
    // SAFETY: The function has no requirements.
    Duration::from_millis(unsafe { GetTickCount64() })
}

pub(crate) fn read_model() -> Option<String> {
    read_registry_text(r"HARDWARE\DESCRIPTION\System\BIOS", "SystemProductName").ok()
}

pub(crate) fn read_locale() -> Option<String> {
    let mut count = 0;
    let mut languages = [0; 1024];
    let mut length = languages.len() as u32;

    // SAFETY: The function writes at most `length` characters into the buffer.
    let result = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            languages.as_mut_ptr(),
            &mut length,
        )
    };

    (result != 0).then(|| text(&languages))
}

fn read_registry_text(key: &str, name: &str) -> windows_registry::Result<String> {
    // The view of a 32-bit program on 64-bit Windows has no MachineGuid.
    LOCAL_MACHINE
        .options()
        .read()
        .wow64_64()
        .open(key)?
        .get_string(name)
}

fn text(buffer: &[u16]) -> String {
    let end = buffer
        .iter()
        .position(|character| *character == 0)
        .unwrap_or(buffer.len());

    String::from_utf16_lossy(&buffer[..end])
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    fn run(program: &str, arguments: &[&str]) -> String {
        let output = Command::new(program).args(arguments).output().unwrap();
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    #[test]
    fn the_hardware_id_is_the_machine_guid_of_the_registry() {
        let output = run(
            "reg",
            &[
                "query",
                r"HKLM\SOFTWARE\Microsoft\Cryptography",
                "/v",
                "MachineGuid",
                "/reg:64",
            ],
        );

        // The test does not print the ID, because the log of a test can be public.
        assert!(
            read_hardware_id().unwrap() == output.split_whitespace().last().unwrap(),
            "The hardware ID is another ID."
        );
    }

    #[test]
    fn the_version_has_the_three_numbers_that_windows_shows() {
        let version = read_platform_version().unwrap();
        let shown = run("cmd", &["/c", "ver"]);

        assert_eq!(version.split('.').count(), 3, "{version}");
        assert!(shown.contains(&version), "{version}: {shown}");
    }

    #[test]
    fn windows_reports_its_own_values() {
        let architecture = read_architecture().unwrap();
        assert!(
            ["amd64", "arm64", "x86"].contains(&architecture.as_str()),
            "{architecture}"
        );

        assert_eq!(
            read_hostname().unwrap().to_lowercase(),
            run("hostname", &[]).to_lowercase()
        );

        let locale = read_locale().unwrap();
        assert!(
            locale.len() >= 2 && !locale.contains(['\0', '_']),
            "{locale:?}"
        );
    }
}
