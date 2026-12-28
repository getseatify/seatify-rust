#[cfg_attr(target_os = "macos", path = "system/macos.rs")]
#[cfg_attr(target_os = "linux", path = "system/linux.rs")]
#[cfg_attr(windows, path = "system/windows.rs")]
#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux", windows)),
    path = "system/other.rs"
)]
mod current;

pub(crate) use current::{
    PLATFORM, read_architecture, read_hardware_id, read_hostname, read_locale, read_model,
    read_platform_version, read_uptime,
};
