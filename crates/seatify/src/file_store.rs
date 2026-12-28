use std::{
    env,
    ffi::OsString,
    fmt::Write as _,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Write as _},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use crate::{LicenseStore, StoreError, random::random_text};

const MAX_IN_USE_WAIT: Duration = Duration::from_millis(500);

// The Go SDK and the Node.js SDK use the same path and the same format, so a vendor can move a program between
// the SDKs without a new activation. A server or a container has no keychain.
pub(crate) struct FileStore {
    dir: Option<PathBuf>,
    file_name: String,
}

impl FileStore {
    pub(crate) fn new(dir: Option<PathBuf>, product_id: &str) -> Self {
        Self {
            dir,
            file_name: format!("license.{}.json", escaped(product_id)),
        }
    }

    fn dir(&self) -> Result<PathBuf, StoreError> {
        match &self.dir {
            Some(dir) => Ok(dir.clone()),
            None => Ok(user_store_dir(|name| env::var_os(name))?.join("seatify")),
        }
    }

    pub(crate) fn path(&self) -> Result<PathBuf, StoreError> {
        Ok(self.dir()?.join(&self.file_name))
    }
}

impl LicenseStore for FileStore {
    fn load(&self) -> Result<Option<Vec<u8>>, StoreError> {
        let path = self.path()?;

        match retry_while_in_use(|| fs::read(&path)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            result => Ok(Some(result?)),
        }
    }

    // The new value is written to another file, which then replaces the stored file in one step. A crash during
    // the write, or another copy of the application, therefore never leaves a part of a value.
    fn save(&self, value: &[u8]) -> Result<(), StoreError> {
        let dir = self.dir()?;
        create_private_dir(&dir)?;

        let path = dir.join(&self.file_name);
        let temporary = dir.join(format!("{}.{}.tmp", self.file_name, random_text()?));
        let result = write_private_file(&temporary, value)
            .and_then(|()| retry_while_in_use(|| fs::rename(&temporary, &path)));
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }

        Ok(result?)
    }

    fn delete(&self) -> Result<(), StoreError> {
        let path = self.path()?;

        match retry_while_in_use(|| fs::remove_file(&path)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => Ok(result?),
        }
    }
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);

    builder.create(dir)
}

fn write_private_file(path: &Path, value: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);

    let mut file = options.open(path)?;
    file.write_all(value)?;
    file.sync_all()
}

// Windows refuses to replace or to open a file for the short time in which another program uses it, such as
// another copy of the application or a virus scanner.
fn retry_while_in_use<T>(operation: impl Fn() -> io::Result<T>) -> io::Result<T> {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;

    let started = Instant::now();
    loop {
        match operation() {
            Err(error)
                if cfg!(windows)
                    && matches!(
                        error.raw_os_error(),
                        Some(ACCESS_DENIED | SHARING_VIOLATION)
                    )
                    && started.elapsed() < MAX_IN_USE_WAIT =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            result => return result,
        }
    }
}

fn user_store_dir(variable: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf, String> {
    let required = |name: &str| {
        variable(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                format!("the environment variable {name} is not set, so the program must set `store_dir`")
            })
    };

    // The folder of %AppData% can follow the user to another device. The stored license belongs to this device.
    if cfg!(windows) {
        return required("LocalAppData");
    }
    if cfg!(target_os = "macos") {
        return Ok(required("HOME")?.join("Library/Application Support"));
    }

    match required("XDG_CONFIG_HOME") {
        Ok(dir) if dir.is_absolute() => Ok(dir),
        Ok(_) => Err("the path in XDG_CONFIG_HOME is relative".to_owned()),
        Err(_) => Ok(required("HOME")?.join(".config")),
    }
}

fn escaped(product_id: &str) -> String {
    let mut text = String::new();
    for byte in product_id.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            text.push(byte.into());
        } else {
            let _ = write!(text, "%{byte:02X}");
        }
    }

    text
}

#[cfg(test)]
mod tests;
