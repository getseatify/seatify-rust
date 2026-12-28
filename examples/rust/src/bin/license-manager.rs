//! This example is a command-line tool that keeps its license with the license manager.

use std::{env, process::ExitCode};

use seatify::{
    ActivateRequest, Error, LicenseFileAlgorithm, LicenseManager, LicenseReason, LicenseState,
    ManagedTrialRequest,
};

const PRODUCT_ID: &str = "<product id>";
const PUBLISHABLE_KEY: &str = "<publishable key>";
const SIGNING_KEY_ID: &str = "<key id>";
const PUBLIC_KEY: &str = "<public key in Base64>";

#[tokio::main]
async fn main() -> Result<ExitCode, Error> {
    let manager = LicenseManager::builder(PRODUCT_ID, PUBLISHABLE_KEY)
        .signing_key(SIGNING_KEY_ID, PUBLIC_KEY)
        .license_file_algorithm(LicenseFileAlgorithm::Encrypted)
        .app_version(env!("CARGO_PKG_VERSION"))
        .build()?;

    manager.start().await;
    let result = run(&manager).await;
    manager.stop().await;

    Ok(match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    })
}

async fn run(manager: &LicenseManager) -> Result<(), String> {
    let mut arguments = env::args().skip(1);
    let command = arguments.next().unwrap_or_default();

    let result = match (command.as_str(), arguments.next()) {
        ("status", _) => Ok(()),
        ("activate", Some(license_key)) => {
            manager.activate(ActivateRequest::new(license_key)).await
        }
        ("trial", _) => manager.start_trial(ManagedTrialRequest::new()).await,
        ("release", _) => manager.release().await,
        _ => {
            return Err(
                "Use one of these commands: status, activate <license key>, trial, release."
                    .to_owned(),
            );
        }
    };
    result.map_err(|error| explain(&error))?;

    show(&manager.state());
    Ok(())
}

fn show(state: &LicenseState) {
    match state {
        LicenseState::Licensed(_) => println!("The license is active."),
        LicenseState::Trial(license) => match license.expires_at {
            Some(end) => println!("The trial ends on {}.", end.date()),
            None => println!("The trial has no end."),
        },
        LicenseState::TrialEnded(_) => println!("The trial has ended."),
        LicenseState::Refused { reason, .. } => println!("The license cannot be used: {reason}"),
        LicenseState::Unverified(_) => println!("Connect to the internet to check the license."),
        LicenseState::StorageUnavailable(error) => {
            println!("The stored license cannot be read: {error}");
        }
        _ => println!("This device has no license."),
    }

    if state.grants_access() {
        for entitlement in state
            .license()
            .iter()
            .flat_map(|license| &license.entitlements)
        {
            println!("The license includes {}.", entitlement.name);
        }
    }
}

fn explain(error: &Error) -> String {
    match error {
        Error::LicenseRefused {
            reason: LicenseReason::LicenseNotFound,
        } => "No license has this key.".to_owned(),
        Error::LicenseRefused {
            reason: LicenseReason::DeviceLimitReached,
        } => "The license is already in use on the maximum number of devices.".to_owned(),
        Error::Network(_) => "Seatify cannot be reached. Check the internet connection.".to_owned(),
        error => error.to_string(),
    }
}
