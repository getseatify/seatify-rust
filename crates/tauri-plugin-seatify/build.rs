#![allow(missing_docs)]

const COMMANDS: &[&str] = &[
    "get_state",
    "subscribe",
    "unsubscribe",
    "notify_network_available",
    "activate",
    "start_trial",
    "refresh",
    "release",
    "stored_license",
    "update_headers",
];

fn main() {
    tauri_plugin::Builder::new(COMMANDS).build();
}
