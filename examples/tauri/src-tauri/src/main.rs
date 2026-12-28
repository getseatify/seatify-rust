//! This example is a Tauri app whose window shows the state of the license.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use tauri::AppHandle;
use tauri_plugin_seatify::{
    SeatifyExt,
    seatify::{LicenseFileAlgorithm, LicenseManager},
};

const PRODUCT_ID: &str = "<product id>";
const PUBLISHABLE_KEY: &str = "<publishable key>";
const SIGNING_KEY_ID: &str = "<key id>";
const PUBLIC_KEY: &str = "<public key in Base64>";

// A user can change the code of the window, so the command checks the license itself.
#[tauri::command]
fn export(app: AppHandle) -> Result<&'static str, &'static str> {
    if app.seatify().state().grants_access() {
        Ok("The export is finished.")
    } else {
        Err("The export needs a license.")
    }
}

fn main() {
    let license = tauri_plugin_seatify::init(
        LicenseManager::builder(PRODUCT_ID, PUBLISHABLE_KEY)
            .signing_key(SIGNING_KEY_ID, PUBLIC_KEY)
            .license_file_algorithm(LicenseFileAlgorithm::Encrypted),
    );

    tauri::Builder::default()
        .plugin(license)
        .invoke_handler(tauri::generate_handler![export])
        .run(tauri::generate_context!())
        .expect("The app cannot start.");
}
