# Seatify for Rust

The Seatify Rust SDK keeps the [Seatify](https://seatify.dev) license of a Rust program or a Tauri app valid. It also starts trials and checks for updates. Every answer from Seatify is verified against the signing keys that the application embeds.

| Package | Registry | Purpose |
| --- | --- | --- |
| [`seatify`](crates/seatify) | crates.io | The SDK for every Rust program |
| [`tauri-plugin-seatify`](crates/tauri-plugin-seatify) | crates.io | The plugin for a Tauri 2 app. It has everything of `seatify`. |
| [`@seatify/tauri`](packages/tauri) | npm | The functions of the plugin for the windows of the app |

## Requirements

- Rust 1.92 or later
- A [Tokio](https://tokio.rs) runtime, which every Tauri app has
- Tauri 2 for `tauri-plugin-seatify`
- macOS, Windows or Linux. On another platform, a Rust program sets its own [device](crates/seatify/README.md#the-device).

## Installation

For a Rust program:

```bash
cargo add seatify
```

For a Tauri app, run the first command in the folder `src-tauri` and the second command in the folder of your `package.json`:

```bash
cargo add tauri-plugin-seatify
```

```bash
npm install @seatify/tauri
```

## Usage

- The [README of `seatify`](crates/seatify/README.md) explains the license manager, trials, license files, updates and errors.
- The [README of `tauri-plugin-seatify`](crates/tauri-plugin-seatify/README.md) explains the setup of the plugin, the permissions, the windows and the updater.
- The folder [`examples`](examples) has small programs that you can run.
- The [Seatify documentation](https://seatify.dev/docs/) has the guides and the API reference.

## Development

These commands run all checks of the crates:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test
```

On Linux, the plugin needs the package `libwebkit2gtk-4.1-dev`.

These commands run all checks of the npm package and of the page in the example. They need [pnpm](https://pnpm.io).

```bash
pnpm install
pnpm check
pnpm test
pnpm build
pnpm check:examples
```

The folder `testdata/vectors` has the test data that all Seatify SDKs share.

## License

The SDK is available under the [MIT license](LICENSE).
