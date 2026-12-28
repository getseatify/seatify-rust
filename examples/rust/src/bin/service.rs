//! This example runs for a long time and follows each change of its license.
//!
//! Set the environment variable `LICENSE_KEY` for the first start.

use std::{env, io, time::Duration};

use seatify::{ActivateRequest, LicenseFileAlgorithm, LicenseManager, LicenseState};

const PRODUCT_ID: &str = "<product id>";
const PUBLISHABLE_KEY: &str = "<publishable key>";
const SIGNING_KEY_ID: &str = "<key id>";
const PUBLIC_KEY: &str = "<public key in Base64>";

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut builder = LicenseManager::builder(PRODUCT_ID, PUBLISHABLE_KEY)
        .signing_key(SIGNING_KEY_ID, PUBLIC_KEY)
        .license_file_algorithm(LicenseFileAlgorithm::Encrypted)
        .app_version(env!("CARGO_PKG_VERSION"));
    // A service often has no user folder. Set the environment variable to a folder that the service can write.
    if let Some(folder) = env::var_os("STATE_DIRECTORY") {
        builder = builder.store_dir(folder);
    }
    let manager = builder.build()?;

    manager.start().await;
    if let (LicenseState::Unlicensed, Ok(license_key)) = (manager.state(), env::var("LICENSE_KEY"))
        && let Err(error) = manager.activate(ActivateRequest::new(license_key)).await
    {
        eprintln!("The license cannot be activated: {error}");
    }

    let mut updates = manager.updates();
    tokio::spawn(async move {
        while let Some(state) = updates.next().await {
            println!("The service has a valid license: {}", state.grants_access());
        }
    });

    tokio::select! {
        () = work(&manager) => {}
        result = stop_signal() => result?,
    }
    manager.stop().await;

    Ok(())
}

async fn work(manager: &LicenseManager) {
    let mut interval = tokio::time::interval(Duration::from_secs(10));
    loop {
        interval.tick().await;
        if manager.state().grants_access() {
            println!("The service does its work.");
        }
    }
}

#[cfg(unix)]
async fn stop_signal() -> io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        _ = terminate.recv() => Ok(()),
    }
}

#[cfg(not(unix))]
async fn stop_signal() -> io::Result<()> {
    tokio::signal::ctrl_c().await
}
