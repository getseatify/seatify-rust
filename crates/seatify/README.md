# Seatify for Rust

`seatify` keeps the [Seatify](https://seatify.dev) license of a Rust program valid. It also starts trials and checks for updates. Every answer from Seatify is verified against the signing keys that the application embeds.

Use [`tauri-plugin-seatify`](https://github.com/getseatify/seatify-rust/tree/main/crates/tauri-plugin-seatify) for a Tauri app.

## Requirements

- Rust 1.92 or later
- A [Tokio](https://tokio.rs) runtime
- macOS, Windows or Linux. On another platform, the application sets its own [device](#the-device).

## Installation

```bash
cargo add seatify
```

## Examples

The folder [`examples`](https://github.com/getseatify/seatify-rust/tree/main/examples) has small programs that you can run: a command-line tool with a license, a service, an update check and a license check without the license manager.

## Usage

Copy the product ID and the publishable key of your product from the Seatify dashboard. Also copy the key ID and the public key of your signing key. Embed these values in your application.

### The license manager

Most applications use only `LicenseManager`. It stores the license, validates it and works without a network:

```rust,no_run
use seatify::{Error, LicenseFileAlgorithm, LicenseManager};

#[tokio::main]
async fn main() -> Result<(), Error> {
    let manager = LicenseManager::builder("<product id>", "<publishable key>")
        .signing_key("<key id>", "<public key in Base64>")
        .license_file_algorithm(LicenseFileAlgorithm::Encrypted)
        .app_version(env!("CARGO_PKG_VERSION"))
        .build()?;

    manager.start().await;

    let state = manager.state();
    if state.grants_access() {
        for entitlement in state.license().iter().flat_map(|license| &license.entitlements) {
            println!("The license includes {}.", entitlement.code);
        }
    }

    manager.stop().await;
    Ok(())
}
```

`license_file_algorithm` must be the algorithm of your policy. Use `Plain` when the policy does not encrypt license files. Leave it out when the policy does not allow offline validation.

With a valid license file, `start` does not wait for the network, and the manager validates the license in the background. `start` does not fail, because the state has the result.

Call `stop` before the program ends. It gives the validation in the background up to two seconds to finish. It also frees the device slot or the process slot of this run. A signal such as Ctrl+C ends a Rust program immediately, so wait for the signal and then call `stop`. The example [`service`](https://github.com/getseatify/seatify-rust/blob/main/examples/rust/src/bin/service.rs) shows this.

Activate the license key that the user enters:

```rust,no_run
use seatify::{ActivateRequest, Error, LicenseManager};

async fn activate(manager: &LicenseManager, license_key: &str) -> Result<(), Error> {
    match manager.activate(ActivateRequest::new(license_key)).await {
        Err(Error::LicenseRefused { reason }) => {
            println!("The license was refused: {reason}");
            Ok(())
        }
        result => result,
    }
}
```

| Method | Purpose |
| --- | --- |
| `activate` | Claims the license and stores it. |
| `start_trial` | Starts the trial of the product and stores it. |
| `refresh` | Validates the stored license. |
| `release` | Frees the device slot and removes the stored license. |
| `forget` | Removes the stored license without a request. |
| `import_license` | Takes over a license that your application stored before it used the manager. |

Decide on `grants_access`. Use the variant of the state to choose the message for the user:

```rust,no_run
use seatify::LicenseState;

fn message(state: &LicenseState) -> String {
    match state {
        LicenseState::Licensed(_) | LicenseState::Trial(_) => "The application is ready.".into(),
        LicenseState::TrialEnded(_) => "The trial has ended.".into(),
        LicenseState::Refused { reason, .. } => format!("The license cannot be used: {reason}"),
        LicenseState::Unverified(_) => "Connect to the internet to check the license.".into(),
        LicenseState::StorageUnavailable(_) => "The stored license cannot be read.".into(),
        _ => "Enter your license key.".into(),
    }
}
```

`updates` gives the current state and then each new state. Use it in a program that runs for a long time, because the state can change at any time:

```rust,no_run
use seatify::LicenseManager;

async fn follow(manager: &LicenseManager) {
    let mut updates = manager.updates();
    while let Some(state) = updates.next().await {
        println!("The application can be used: {}", state.grants_access());
    }
}
```

### Work in the background

From `start` until `stop`, the manager does this work without a call:

| Work | Time |
| --- | --- |
| It validates the license. | After each start and then every seven days, at the expiry date of the license, and at the end of its grace period |
| It renews the license file. | When a quarter of the lifetime of the file is left |
| It sends the heartbeats of the policy. | Shortly before each interval ends |
| It tries a failed validation again. | After one hour |
| It tries a failed heartbeat again. | After a quarter of the interval |

Set `refresh_interval` and `retry_interval` to change the seven days and the hour. Seatify can also ask the manager to wait longer.

The work runs on the Tokio runtime of the latest call. It ends when your application drops the manager. Only `stop` frees the device slot or the process slot.

When `start_trial` cannot reach Seatify, the call fails, and the manager tries the start again after `retry_interval`. `is_trial_start_pending` then returns `true`.

`last_error` returns the error of the latest validation. While the license file is valid, a failed validation does not change the state.

Call `notify_network_available` when your program detects that the network came back. The manager then immediately runs the work that failed on the network.

### The stored license

The manager stores the license in a file that only the user can read. The file is in the folder `seatify` in one of these places:

| Platform | Place |
| --- | --- |
| macOS | `~/Library/Application Support` |
| Windows | `%LocalAppData%` |
| Linux | `$XDG_CONFIG_HOME`, or `~/.config` |

A system service often has no user folder. Set `store_dir` for it, such as `/var/lib/myapp`. To keep the license in another place, such as a keychain, implement the trait `LicenseStore` and pass it to `store`.

Several copies of your application can share the stored license. A copy never brings back a license that another copy released or replaced.

### Requests

`LicenseClient` sends one request for each endpoint of the License API and stores no data. Use it when the license manager does not fit your application:

```rust,no_run
use seatify::{ClaimRequest, Error, LicenseClient};

async fn claim(license_key: &str) -> Result<bool, Error> {
    let client = LicenseClient::builder("<publishable key>")
        .signing_key("<key id>", "<public key in Base64>")
        .build()?;

    let check = client.claim(ClaimRequest::new(license_key)).await?;
    if let Some(reason) = &check.reason {
        println!("The license was refused: {reason}");
    }
    Ok(check.valid)
}
```

A refused license is a result and not an error. Decide on `valid`, and use `reason` to choose the message for the user.

| Method | Purpose |
| --- | --- |
| `ping` | Checks the publishable key and the connection. |
| `claim` | Claims the license for the device and the user. |
| `validate` | Checks the license. Call it on each start. |
| `heartbeat` | Starts the heartbeat lease of the device again. |
| `release` | Frees the device slot. |
| `check_out` | Returns a signed license file for a check without a network. |
| `start_trial` | Starts the trial of the product, or returns the trial of the device. |
| `spawn_process`, `process_heartbeat`, `exit_process` | Count the copies of the application that run on the device. |

A request ends when your application drops its future. Set `timeout` in the builder to limit the time of each request.

### Users

If the policy binds users, pass the user in the activation or in the claim:

```rust,no_run
use seatify::{ActivateRequest, Error, LicenseManager, LicenseUser};

async fn activate(manager: &LicenseManager, license_key: &str) -> Result<(), Error> {
    let user = LicenseUser::new("user-42").email("ada@example.com");

    manager.activate(ActivateRequest::new(license_key).user(user)).await
}
```

### The device

The SDK identifies the device by a hash of its hardware ID. The hardware ID never leaves the device. All Seatify SDKs send the same fingerprint on one device.

The hardware ID exists on macOS, Windows and Linux. A container often has no hardware ID, and the methods then return `Error::FingerprintUnavailable`. Set your own fingerprint in the builder in this case:

```rust,no_run
use seatify::{Device, LicenseManager};

let builder = LicenseManager::builder("<product id>", "<publishable key>")
    .device(Device::new("<your own value>"));
```

The SDK does not send the name of the device, because the name often contains the name of a person. To send it, call `include_hostname`.

### Device details

The dashboard shows where your application runs. Call these methods of the builder of `LicenseManager` or `LicenseClient` to choose the details:

| Method | Effect |
| --- | --- |
| `app_version`, `app_build` | Sends the version and the build of your application. |
| `omit_platform` | Does not send the platform, the version of the operating system and the architecture. |
| `include_model` | Sends the model of the device. |
| `include_locale` | Sends the preferred language of the user. |

### Work without a network

The license manager does this work for you. With `LicenseClient`, call `check_out` after each successful validation. Store the license file and the date `signed_at` next to the license key.

When Seatify cannot be reached, open the stored file and check it:

```rust,no_run
use seatify::{
    Error, LicenseFileAlgorithm, LicenseFileCheck, OpenLicenseFileRequest, open_license_file,
    time::OffsetDateTime,
};

fn check(
    license_file: &str,
    license_key: &str,
    latest_seen_at: OffsetDateTime,
) -> Result<LicenseFileCheck, Error> {
    let contents = open_license_file(
        OpenLicenseFileRequest::new(license_file, license_key, LicenseFileAlgorithm::Encrypted)
            .signing_key("<key id>", "<public key in Base64>"),
    )?;

    contents.check(Some(latest_seen_at))
}
```

The algorithm must be the algorithm of your policy.

Store `latest_seen_at` of the result after each check, and pass it to the next check. The file is then refused when the clock of the device is set back. If you set `device` in the client, set the same value in `OpenLicenseFileRequest`.

`check` returns `Error::LicenseFileExpired` when the lifetime of the file has ended. Ask the user to connect to the internet, and check out a new file.

### Updates

`DistributionClient` checks for an update of your application. It uses the same signing keys:

```rust,no_run
use seatify::{DistributionClient, Error, UpdateRequest};

async fn check_for_update(license_key: &str) -> Result<(), Error> {
    let distribution = DistributionClient::builder("<product id>")
        .signing_key("<key id>", "<public key in Base64>")
        .build()?;

    let request = UpdateRequest::new(env!("CARGO_PKG_VERSION")).license_key(license_key);
    let check = distribution.check_for_update(request).await?;
    if let Some(update) = check.update {
        println!("Version {} is available.", update.version);
    }
    Ok(())
}
```

The version must be a semantic version without the prefix `v`, such as `1.4.0`. The SDK sends the platform and the architecture of the running build. Leave out `license_key` when the distribution setting of your product is `open`.

These methods of `UpdateRequest` change the check:

| Method | Effect |
| --- | --- |
| `channel` | Uses another channel than the channel of the version, such as `ReleaseChannel::Beta`. |
| `constraint` | Offers only versions on one line, such as `"2"` or `"2.1"`. |
| `platform`, `arch` | Choose the file for another platform or architecture. |
| `any_platform` | Matches files of every platform. Use it for a file that has no platform. |
| `filetype` | Chooses the file type when a release has several files for one platform. |
| `device` | Shows the device in the activity of the license. Pass the device that your application claims the license with. |

If your application downloads the update itself, take the file from `update.artifact`. It is `None` when no single file matches the check. Send the license key with the download. `update_headers` of the license manager returns the headers.

Verify the downloaded file with `verify` before you install it. It returns `Error::InvalidArtifact` when the file is not the file of the release. Delete the file in this case. The SDK does not install the update. The example [`updates`](https://github.com/getseatify/seatify-rust/blob/main/examples/rust/src/bin/updates.rs) shows all steps.

### Errors

Every method returns the enum `Error`. Its variant names the cause. For example, `Error::InvalidSignature` means that the answer has no valid signature. Handle such an answer as if the API could not be reached.

Some variants have more data, such as the time to wait in `Error::RateLimited`. The text of an error is for developers. Show the users of your application your own message for each error. The [reference of the crate](https://docs.rs/seatify) describes every variant.

A later version can add a variant to `Error` and to `LicenseState`, so a `match` needs a case for the other values.

## Documentation

The [Seatify documentation](https://seatify.dev/docs/) has the guides, and [docs.rs](https://docs.rs/seatify) has the reference of the crate.

## License

The crate is available under the [MIT license](https://github.com/getseatify/seatify-rust/blob/main/LICENSE).
