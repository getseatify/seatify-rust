//! This example checks for an update, downloads the file and verifies it.
//!
//! Set the environment variable `LICENSE_KEY` for a licensed product. An open product needs no license key.

use std::{
    env,
    error::Error,
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};

use seatify::{Artifact, DistributionClient, UpdateRequest};

const PRODUCT_ID: &str = "<product id>";
const SIGNING_KEY_ID: &str = "<key id>";
const PUBLIC_KEY: &str = "<public key in Base64>";

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let distribution = DistributionClient::builder(PRODUCT_ID)
        .signing_key(SIGNING_KEY_ID, PUBLIC_KEY)
        .build()?;

    let license_key = env::var("LICENSE_KEY").ok();
    let mut request = UpdateRequest::new(env!("CARGO_PKG_VERSION"));
    request.license_key = license_key.clone();

    let check = distribution.check_for_update(request).await?;
    if let Some(reason) = check.reason {
        println!("The license cannot be used: {reason}");
        return Ok(());
    }
    let Some(update) = check.update else {
        println!("This is the newest version.");
        return Ok(());
    };
    let Some(artifact) = update.artifact else {
        println!(
            "Version {} has no single file for this device.",
            update.version
        );
        return Ok(());
    };
    println!("Version {} is available.", update.version);

    let folder = tempfile::tempdir()?;
    let file = download(&artifact, license_key.as_deref(), folder.path()).await?;
    distribution.verify(&artifact, &file).await?;
    // The folder is deleted after an error, and a verified file stays.
    let _ = folder.keep();
    println!(
        "The file is verified and can be installed: {}",
        file.display()
    );

    Ok(())
}

async fn download(
    artifact: &Artifact,
    license_key: Option<&str>,
    folder: &Path,
) -> Result<PathBuf, Box<dyn Error>> {
    let mut request = reqwest::Client::new().get(&artifact.url);
    if let Some(license_key) = license_key {
        request = request.header("Seatify-License-Key", license_key);
    }
    let mut response = request.send().await?.error_for_status()?;

    let name = Path::new(&artifact.filename)
        .file_name()
        .ok_or("The file has no name.")?;
    let path = folder.join(name);
    let mut file = File::create(&path)?;
    while let Some(chunk) = response.chunk().await? {
        file.write_all(&chunk)?;
    }

    Ok(path)
}
