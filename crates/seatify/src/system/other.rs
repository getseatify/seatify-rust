use std::{
    env::consts::{ARCH, OS},
    sync::LazyLock,
    time::{Duration, Instant},
};

pub(crate) const PLATFORM: &str = OS;

pub(crate) fn read_hardware_id() -> Result<String, String> {
    Err(format!("the SDK cannot read a hardware ID on {OS}"))
}

pub(crate) fn read_hostname() -> Option<String> {
    None
}

pub(crate) fn read_platform_version() -> Option<String> {
    None
}

pub(crate) fn read_architecture() -> Option<String> {
    let architecture = match ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };

    Some(architecture.to_owned())
}

pub(crate) fn read_uptime() -> Duration {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);

    START.elapsed()
}

pub(crate) fn read_model() -> Option<String> {
    None
}

pub(crate) fn read_locale() -> Option<String> {
    None
}
