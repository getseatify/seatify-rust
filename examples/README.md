# Examples

The constants at the top of each program hold placeholders. Replace them with the values of your product from the Seatify dashboard.

The programs expect a policy that encrypts license files. For a policy with plain license files, use `LicenseFileAlgorithm::Plain`. For a policy without offline validation, leave `license_file_algorithm` out.

| Example | It shows |
| --- | --- |
| [`license-manager`](rust/src/bin/license-manager.rs) | A command-line tool that activates a license, starts a trial, shows the state and releases the license |
| [`service`](rust/src/bin/service.rs) | A program that runs for a long time, follows each change of the state and stops cleanly |
| [`updates`](rust/src/bin/updates.rs) | An update check, a download and the verification of the downloaded file |
| [`license-client`](rust/src/bin/license-client.rs) | A license check without the license manager, with a license file for the time without a network |
| [`tauri`](tauri) | A Tauri app whose window activates a license, starts a trial and shows the state. A command checks the license in Rust. |

Clone the repository, and run an example from its root folder:

```bash
cargo run -p seatify-examples --bin license-manager -- status
```

The Tauri app also needs Node.js and [pnpm](https://pnpm.io). On Linux, install the [system packages of Tauri](https://v2.tauri.app/start/prerequisites/) first. These commands start the app:

```bash
pnpm install
pnpm build
pnpm --dir examples/tauri start
```
