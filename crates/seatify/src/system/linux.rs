use std::{env, ffi::CStr, fs, io, mem::MaybeUninit, time::Duration};

pub(crate) const PLATFORM: &str = "linux";

pub(crate) fn read_hardware_id() -> io::Result<String> {
    fs::read_to_string("/etc/machine-id")
}

pub(crate) fn read_hostname() -> Option<String> {
    system_name().map(|name| text(&name.nodename))
}

pub(crate) fn read_platform_version() -> Option<String> {
    let os_release = fs::read_to_string("/etc/os-release")
        .or_else(|_| fs::read_to_string("/usr/lib/os-release"))
        .ok()?;

    distribution(&os_release)
}

pub(crate) fn read_architecture() -> Option<String> {
    architecture(&text(&system_name()?.machine)).map(str::to_owned)
}

// The type `Instant` of the standard library does not count while the device sleeps.
pub(crate) fn read_uptime() -> Duration {
    // SAFETY: A value with only zeros is valid.
    let mut uptime: libc::timespec = unsafe { MaybeUninit::zeroed().assume_init() };

    // SAFETY: The function writes one value into the reference.
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut uptime) };

    Duration::new(uptime.tv_sec as u64, uptime.tv_nsec as u32)
}

pub(crate) fn read_model() -> Option<String> {
    // An ARM board, such as a Raspberry Pi, has a device tree and no DMI table. The text in the device tree
    // ends with a null byte.
    fs::read_to_string("/sys/class/dmi/id/product_name")
        .or_else(|_| fs::read_to_string("/proc/device-tree/model"))
        .ok()
        .map(|model| model.replace('\0', ""))
}

pub(crate) fn read_locale() -> Option<String> {
    locale(|name| env::var(name).ok())
}

fn system_name() -> Option<libc::utsname> {
    let mut name = MaybeUninit::uninit();

    // SAFETY: The function fills the whole value when it returns 0.
    unsafe { (libc::uname(name.as_mut_ptr()) == 0).then(|| name.assume_init()) }
}

fn text(field: &[libc::c_char]) -> String {
    // SAFETY: The kernel ends each field with a null byte.
    unsafe { CStr::from_ptr(field.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

// The kernel reports the processor, also to a 32-bit program. A 32-bit program can see an ARM processor with
// 64 bits as armv8l.
fn architecture(machine: &str) -> Option<&'static str> {
    match machine {
        "x86_64" => Some("amd64"),
        "aarch64" | "armv8l" => Some("arm64"),
        "i386" | "i486" | "i586" | "i686" => Some("x86"),
        _ if machine.starts_with("arm") => Some("arm"),
        _ => None,
    }
}

fn distribution(os_release: &str) -> Option<String> {
    let value = |name: &str| {
        os_release
            .lines()
            .filter_map(|line| line.trim().split_once('='))
            .find_map(|(key, value)| (key == name).then(|| value.trim_matches(['"', '\''])))
            .filter(|value| !value.is_empty())
    };

    let id = value("ID")?;
    Some(match value("VERSION_ID") {
        Some(version) => format!("{id} {version}"),
        None => id.to_owned(),
    })
}

// The variables are in the order in which a Linux program reads them. The language comes from the first
// variable that is set.
fn locale(variable: impl Fn(&str) -> Option<String>) -> Option<String> {
    let value = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|name| variable(name).filter(|value| !value.is_empty()))?;

    match value.split(['.', '@']).next()? {
        "C" | "POSIX" => None,
        language => Some(language.replace('_', "-")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Environment = &'static [(&'static str, &'static str)];

    #[test]
    fn the_architecture_is_the_one_of_the_processor() {
        let cases = [
            ("x86_64", Some("amd64")),
            ("aarch64", Some("arm64")),
            ("armv8l", Some("arm64")),
            ("armv7l", Some("arm")),
            ("armv6l", Some("arm")),
            ("i686", Some("x86")),
            ("riscv64", None),
        ];

        for (machine, expected) in cases {
            assert_eq!(architecture(machine), expected, "{machine}");
        }
    }

    #[test]
    fn the_version_starts_with_the_distribution() {
        let cases = [
            (
                "PRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\nVERSION_ID=\"24.04\"\nVERSION_CODENAME=noble\nID=ubuntu\nID_LIKE=debian\n",
                Some("ubuntu 24.04"),
            ),
            (
                "NAME=\"Arch Linux\"\nID=arch\nBUILD_ID=rolling\n",
                Some("arch"),
            ),
            (
                "ID='opensuse-leap'\r\nVERSION_ID='15.6'\r\n",
                Some("opensuse-leap 15.6"),
            ),
            ("VERSION_ID=1\n", None),
            ("", None),
        ];

        for (os_release, expected) in cases {
            assert_eq!(
                distribution(os_release).as_deref(),
                expected,
                "{os_release:?}"
            );
        }
    }

    #[test]
    fn the_locale_comes_from_the_first_variable_that_is_set() {
        const GERMAN: (&str, &str) = ("LANG", "de_DE.UTF-8");
        const FRENCH: (&str, &str) = ("LC_MESSAGES", "fr_FR.UTF-8");
        let cases: [(Environment, Option<&str>); 7] = [
            (&[GERMAN], Some("de-DE")),
            (&[GERMAN, FRENCH], Some("fr-FR")),
            (&[GERMAN, FRENCH, ("LC_ALL", "es_ES@euro")], Some("es-ES")),
            (&[GERMAN, ("LC_ALL", "")], Some("de-DE")),
            (&[("LANG", "C.UTF-8")], None),
            (&[("LANG", "POSIX")], None),
            (&[], None),
        ];

        for (environment, expected) in cases {
            let result = locale(|name| {
                environment
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            });
            assert_eq!(result.as_deref(), expected, "{environment:?}");
        }
    }

    #[test]
    fn the_system_reports_its_own_values() {
        assert!(read_architecture().is_some());

        let kernel_hostname = fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
        assert_eq!(read_hostname().unwrap(), kernel_hostname.trim_end());

        if let Ok(os_release) = fs::read_to_string("/etc/os-release") {
            let version = read_platform_version().unwrap();
            assert!(os_release.contains(version.split(' ').next().unwrap()));
        }
    }
}
