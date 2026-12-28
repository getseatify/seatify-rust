# Seatify for Tauri

`tauri-plugin-seatify` keeps the [Seatify](https://seatify.dev) license of a Tauri app valid. It also starts trials and gives the Tauri updater its headers. Every answer from Seatify is verified against the signing keys that the application embeds.

The plugin exports everything of [`seatify`](https://github.com/getseatify/seatify-rust/tree/main/crates/seatify) as `tauri_plugin_seatify::seatify`, and it adds these parts:

- It starts the license manager with the app, and it stops the manager when the app exits.
- It runs the work that is due when the user comes back to the app, and when the network comes back.
- It gives the state of the license to your windows, through the npm package `@seatify/tauri`.

## Requirements

- Rust 1.92 or later
- Tauri 2
- macOS, Windows or Linux. The plugin does not support iOS and Android.

## Installation

Run this command in the folder `src-tauri`:

```bash
cargo add tauri-plugin-seatify
```

Install the functions for your windows in the folder of your `package.json`:

```bash
npm install @seatify/tauri
```

## Usage

Copy the product ID and the publishable key of your product from the Seatify dashboard. Also copy the key ID and the public key of your signing key. Embed these values in your application.

The folder [`examples/tauri`](https://github.com/getseatify/seatify-rust/tree/main/examples/tauri) has a small app that you can run.

### The plugin

Add the plugin with the configuration of its license manager:

```rust,ignore
use tauri_plugin_seatify::seatify::{LicenseFileAlgorithm, LicenseManager};

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_seatify::init(
            LicenseManager::builder("<product id>", "<publishable key>")
                .signing_key("<key id>", "<public key in Base64>")
                .license_file_algorithm(LicenseFileAlgorithm::Encrypted),
        ))
        .run(tauri::generate_context!())
        .expect("The app cannot start.");
}
```

`license_file_algorithm` must be the algorithm of your policy. Use `Plain` when the policy does not encrypt license files. Leave it out when the policy does not allow offline validation.

The plugin starts the manager during the setup of the app. It takes the version of the app from the Tauri configuration.

The manager stops when the app exits or restarts. The exit waits for the last request, but for at most two seconds. Tauri does not see a call of `std::process::exit`, so call `app.seatify().stop().await` before it.

The [README of `seatify`](https://github.com/getseatify/seatify-rust/blob/main/crates/seatify/README.md) explains the states, the methods and the schedule of the manager. It also explains the device, license files and errors.

### The check in Rust

A user can change the code of a window. Check the license in Rust before a command does its work:

```rust,no_run
use tauri_plugin_seatify::SeatifyExt;

#[tauri::command]
fn export(app: tauri::AppHandle) -> Result<(), String> {
    if !app.seatify().state().grants_access() {
        return Err("The export needs a license.".to_owned());
    }
    Ok(())
}
```

`app.seatify()` returns the license manager.

### Permissions

A window needs a permission for each function. Add the permissions to the capability of the window, such as `src-tauri/capabilities/default.json`:

```json
{
  "identifier": "default",
  "windows": ["main"],
  "permissions": [
    "core:default",
    "seatify:default",
    "seatify:allow-activate",
    "seatify:allow-start-trial"
  ]
}
```

| Permission | Functions of `@seatify/tauri` |
| --- | --- |
| `seatify:default` | `getState` and `onStateChange` |
| `seatify:allow-activate` | `activate` |
| `seatify:allow-start-trial` | `startTrial` |
| `seatify:allow-refresh` | `refresh` |
| `seatify:allow-release` | `release` |
| `seatify:allow-stored-license` | `storedLicense`, which returns the license key and the user |
| `seatify:allow-update-headers` | `updateHeaders`, which returns the license key |

### The windows

The page can follow the state and activate a license:

```js
import { activate, onStateChange, SeatifyError } from "@seatify/tauri";

await onStateChange((state) => {
  if (state.grantsAccess) {
    showApplication(state.license.entitlements);
  } else {
    askForLicenseKey(state.type);
  }
});

try {
  await activate({ licenseKey });
} catch (error) {
  if (error instanceof SeatifyError) {
    showMessage(error.reason ?? error.code);
  }
}
```

The state has neither the license key nor the user. The package has types for TypeScript.

### The stored license

The manager stores the license in the folder `seatify` in the local data folder of the app. Only the user can read the file. Set `store_dir` or `store` of the manager to keep the license in another place.

### Updates with tauri-plugin-updater

`tauri-plugin-updater` can download and install the releases of your product. Give it the headers of the license for each check. This is the check in Rust:

```rust,ignore
use tauri_plugin_seatify::SeatifyExt;
use tauri_plugin_updater::UpdaterExt;

let update = app
    .updater_builder()
    .headers(app.seatify().update_headers())
    .build()?
    .check()
    .await?;
```

This is the check in a window, which needs the permission `seatify:allow-update-headers`:

```js
import { updateHeaders } from "@seatify/tauri";
import { check } from "@tauri-apps/plugin-updater";

const update = await check({ headers: await updateHeaders() });
```

The headers have the license key and the fingerprint of the device. Read them again before each check, because the license can change. The guide [Update a Tauri application](https://seatify.dev/docs/guides/updaters/tauri-updates/) explains the endpoint and the release files.

On Windows, the installer can fail to start, such as when the user declines the question of the system. The app then continues with a stopped manager. Call `app.seatify().start().await` after such an error, and call `stop` yourself before the app exits.

## Documentation

The [Seatify documentation](https://seatify.dev/docs/) has the guides, and [docs.rs](https://docs.rs/tauri-plugin-seatify) has the reference of the plugin.

## License

The plugin is available under the [MIT license](https://github.com/getseatify/seatify-rust/blob/main/LICENSE).
