# Seatify for the windows of a Tauri app

`@seatify/tauri` gives the windows of a Tauri app the state of its [Seatify](https://seatify.dev) license. A window can also activate a license and start a trial.

The package needs the plugin [`tauri-plugin-seatify`](https://github.com/getseatify/seatify-rust/tree/main/crates/tauri-plugin-seatify), which keeps the license valid in Rust. The README of the plugin explains the setup, the permissions and the updater.

## Installation

Add the plugin in the folder `src-tauri`, and install this package in the folder of your `package.json`:

```bash
cargo add tauri-plugin-seatify
```

```bash
npm install @seatify/tauri
```

## Usage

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

| Function | Purpose | Permission |
| --- | --- | --- |
| `getState` | Returns the current state. | `seatify:default` |
| `onStateChange` | Calls a function with the current state and with each new state. | `seatify:default` |
| `activate` | Activates a license key. | `seatify:allow-activate` |
| `startTrial` | Starts the trial of the product. | `seatify:allow-start-trial` |
| `refresh` | Validates the stored license. | `seatify:allow-refresh` |
| `release` | Frees the device slot and removes the stored license. | `seatify:allow-release` |
| `storedLicense` | Returns the license key and the user. | `seatify:allow-stored-license` |
| `updateHeaders` | Returns the headers for `@tauri-apps/plugin-updater`. | `seatify:allow-update-headers` |

A user can change the code of a window, so check the license in Rust too. The package has types for TypeScript.

## Documentation

The [Seatify documentation](https://seatify.dev/docs/) has the guides and the API reference.

## License

The package is available under the [MIT license](https://github.com/getseatify/seatify-rust/blob/main/LICENSE).
