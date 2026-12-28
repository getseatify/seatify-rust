//! The [Seatify](https://seatify.dev) plugin for Tauri 2.
//!
//! The plugin keeps the license of a desktop app valid with a [`LicenseManager`]. Give the plugin the configuration of
//! the manager:
//!
//! ```no_run
//! use tauri_plugin_seatify::seatify::{LicenseFileAlgorithm, LicenseManager};
//!
//! # fn configure() -> tauri::Builder<tauri::Wry> {
//! tauri::Builder::default().plugin(tauri_plugin_seatify::init(
//!     LicenseManager::builder("<product id>", "<publishable key>")
//!         .signing_key("<key id>", "<public key in Base64>")
//!         .license_file_algorithm(LicenseFileAlgorithm::Encrypted),
//! ))
//! # }
//! ```
//!
//! The windows use the npm package `@seatify/tauri`. A user can change the code of a window, so check the license in
//! Rust before a command does its work:
//!
//! ```no_run
//! use tauri_plugin_seatify::SeatifyExt;
//!
//! #[tauri::command]
//! fn export(app: tauri::AppHandle) -> Result<(), String> {
//!     if !app.seatify().state().grants_access() {
//!         return Err("The app has no license.".to_owned());
//!     }
//!     Ok(())
//! }
//! ```
//!
//! # Permissions
//!
//! The permission `seatify:default` lets a window read the state of the license. A window needs its own permission for
//! each other function:
//!
//! | Permission | Function of `@seatify/tauri` |
//! | --- | --- |
//! | `seatify:allow-activate` | `activate` |
//! | `seatify:allow-start-trial` | `startTrial` |
//! | `seatify:allow-refresh` | `refresh` |
//! | `seatify:allow-release` | `release` |
//! | `seatify:allow-stored-license` | `storedLicense`, which gives the license key and the user |
//! | `seatify:allow-update-headers` | `updateHeaders`, which gives the license key |

use std::sync::Arc;

use seatify::{LicenseManager, LicenseManagerBuilder};
use tauri::{
    Manager, RunEvent, Runtime, WindowEvent,
    plugin::{Builder, TauriPlugin},
    webview::PageLoadEvent,
};

use crate::{stop_on_exit::StopOnExit, subscriptions::Subscriptions};

mod commands;
mod stop_on_exit;
mod subscriptions;
#[cfg(test)]
mod tests;
mod window_error;
mod window_state;

pub use seatify;

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

const USER_AGENT: &str = concat!("seatify-tauri/", env!("CARGO_PKG_VERSION"));

// A webview reports the return of the network, and Tauri does not.
const NETWORK_SCRIPT: &str = r#"
window.addEventListener("online", () => {
  window.__TAURI_INTERNALS__.invoke("plugin:seatify|notify_network_available").catch(() => {});
});
"#;

struct Seatify(Arc<LicenseManager>);

/// Gives the [`LicenseManager`] of the plugin to the Rust code of the app.
pub trait SeatifyExt<R: Runtime> {
    /// Returns the license manager.
    ///
    /// # Panics
    ///
    /// The method panics when the app has not added the plugin of [`init`].
    fn seatify(&self) -> &LicenseManager;
}

impl<R: Runtime, T: Manager<R>> SeatifyExt<R> for T {
    fn seatify(&self) -> &LicenseManager {
        &self.state::<Seatify>().inner().0
    }
}

/// Creates the plugin with the configuration of its license manager.
///
/// The plugin does this work by itself:
///
/// - It starts the manager during the setup of the app. The state is `loading` until the start has finished.
/// - It takes the version of the app from the Tauri config.
/// - It stores the license in the folder `seatify` in the local data folder of the app. Another
///   [`store_dir`](LicenseManagerBuilder::store_dir) or [`store`](LicenseManagerBuilder::store) changes this.
/// - It runs the work that is due when the user comes back to the app, and when a window reports that the network came
///   back.
/// - It stops the manager when the app exits or restarts, and before `tauri-plugin-updater` runs an installer. The app
///   waits for the last request, but for at most two seconds. Call [`LicenseManager::stop`] yourself before
///   `std::process::exit`.
///
/// On Windows, the installer of `tauri-plugin-updater` can fail to start, such as when the user declines the question of
/// the system. The app then continues with a stopped manager. Call [`LicenseManager::start`] after such an error, and
/// call [`LicenseManager::stop`] yourself before the app exits.
///
/// The plugin supports macOS, Windows and Linux. An app has one plugin, so it has the license of one product.
///
/// The app does not start when the configuration is not valid. The error of the setup then has the cause, such as
/// [`InvalidSigningKey`](seatify::Error::InvalidSigningKey).
pub fn init<R: Runtime>(manager: LicenseManagerBuilder) -> TauriPlugin<R> {
    Builder::new("seatify")
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::subscribe,
            commands::unsubscribe,
            commands::notify_network_available,
            commands::activate,
            commands::start_trial,
            commands::refresh,
            commands::release,
            commands::stored_license,
            commands::update_headers,
        ])
        .js_init_script(NETWORK_SCRIPT)
        .setup(move |app, _| {
            let store_dir = app.path().app_local_data_dir().ok();
            let manager = manager
                .app_defaults(
                    USER_AGENT,
                    app.package_info().version.to_string(),
                    store_dir.map(|dir| dir.join("seatify")),
                )
                .build()?;
            let manager = Arc::new(manager);

            app.manage(Seatify(manager.clone()));
            app.manage(Subscriptions::default());
            app.resources_table().add(StopOnExit(manager.clone()));

            let mut updates = manager.updates();
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                while let Some(state) = updates.next().await {
                    app.state::<Subscriptions>().show(&state);
                }
            });
            tauri::async_runtime::spawn(async move { manager.start().await });

            Ok(())
        })
        .on_page_load(|webview, page| {
            // The earlier page of the webview can no longer receive a state.
            if page.event() == PageLoadEvent::Started {
                webview
                    .state::<Subscriptions>()
                    .remove_webview(webview.label());
            }
        })
        .on_event(|app, event| {
            if let RunEvent::WindowEvent { label, event, .. } = event {
                match event {
                    WindowEvent::Focused(true) => {
                        let manager = app.state::<Seatify>().0.clone();
                        tauri::async_runtime::spawn(async move { manager.notify_active().await });
                    }
                    WindowEvent::Destroyed => app.state::<Subscriptions>().remove_window(label),
                    _ => {}
                }
            }
        })
        .build()
}
