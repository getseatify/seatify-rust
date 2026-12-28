//! This example checks a license without the license manager. It keeps a license file for the time without a network.

use std::{env, error::Error, fs};

use seatify::{
    ClaimRequest, LicenseClient, LicenseFileAlgorithm, LicenseRequest, OpenLicenseFileRequest,
    open_license_file,
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

const PUBLISHABLE_KEY: &str = "<publishable key>";
const SIGNING_KEY_ID: &str = "<key id>";
const PUBLIC_KEY: &str = "<public key in Base64>";
const STORED_FILE: &str = "license.json";

#[derive(Deserialize, Serialize)]
struct Stored {
    license_file: String,
    #[serde(with = "time::serde::rfc3339")]
    latest_seen_at: OffsetDateTime,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let license_key = env::args().nth(1).ok_or("Pass a license key.")?;
    let client = LicenseClient::builder(PUBLISHABLE_KEY)
        .signing_key(SIGNING_KEY_ID, PUBLIC_KEY)
        .build()?;

    match check_online(&client, &license_key).await {
        Err(seatify::Error::Network(_)) => check_offline(&license_key),
        Err(error) => Err(error.into()),
        Ok(Some(stored)) => store(&stored),
        Ok(None) => Ok(()),
    }
}

async fn check_online(
    client: &LicenseClient,
    license_key: &str,
) -> Result<Option<Stored>, seatify::Error> {
    let check = client.claim(ClaimRequest::new(license_key)).await?;
    if let Some(reason) = check.reason {
        println!("The license cannot be used: {reason}");
        return Ok(None);
    }
    println!("Seatify confirmed the license.");

    let check_out = client.check_out(LicenseRequest::new(license_key)).await?;
    Ok(check_out.license_file.map(|license_file| Stored {
        license_file,
        latest_seen_at: check_out.signed_at,
    }))
}

fn check_offline(license_key: &str) -> Result<(), Box<dyn Error>> {
    let mut stored: Stored = serde_json::from_slice(&fs::read(STORED_FILE)?)?;
    let contents = open_license_file(
        OpenLicenseFileRequest::new(
            &stored.license_file,
            license_key,
            LicenseFileAlgorithm::Encrypted,
        )
        .signing_key(SIGNING_KEY_ID, PUBLIC_KEY),
    )?;

    let check = contents.check(Some(stored.latest_seen_at))?;
    stored.latest_seen_at = check.latest_seen_at;
    store(&stored)?;

    if check.valid {
        println!("The license file confirmed the license.");
    } else {
        println!("The license has expired.");
    }
    Ok(())
}

fn store(stored: &Stored) -> Result<(), Box<dyn Error>> {
    Ok(fs::write(STORED_FILE, serde_json::to_vec(stored)?)?)
}
