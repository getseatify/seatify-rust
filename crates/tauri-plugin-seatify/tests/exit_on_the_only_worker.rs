#![allow(missing_docs)]

use std::{
    fs,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tauri::test::{mock_builder, mock_context, noop_assets};
use tauri_plugin_seatify::{
    SeatifyExt,
    seatify::{Device, LicenseManager, LicenseState, Transport, TransportFuture, http::Request},
};

struct TestTransport(Arc<Mutex<Vec<String>>>);

impl Transport for TestTransport {
    fn send(&self, request: Request<Vec<u8>>) -> TransportFuture<'_> {
        let path = request.uri().path().to_owned();
        self.0.lock().unwrap().push(path);
        Box::pin(async { Err("the test has no network".into()) })
    }
}

// The runtime of Tauri is global, so this test has a process of its own.
#[test]
fn an_exit_on_the_only_worker_of_the_runtime_releases_the_device() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    tauri::async_runtime::set(runtime.handle().clone());

    let store = tempfile::tempdir().unwrap();
    fs::write(
        store.path().join("license.prod000000000001.json"),
        r#"{
            "version": 1,
            "license_key": "ATLAS-7AB34-BAMJ7-SB9H4-QXJTT",
            "latest_seen_at": "2026-12-28T10:00:00Z",
            "heartbeat_seconds": 3600
        }"#,
    )
    .unwrap();
    let requests = Arc::default();
    let manager = LicenseManager::builder("prod000000000001", "sfy_pk_test")
        .signing_key(
            "testkey000000001",
            "11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=",
        )
        .device(Device::new("test-fingerprint"))
        .store_dir(store.path())
        .transport(TestTransport(Arc::clone(&requests)));
    let app = mock_builder()
        .plugin(tauri_plugin_seatify::init(manager))
        .build(mock_context(noop_assets()))
        .unwrap();

    let started = Instant::now();
    while !matches!(app.seatify().state(), LicenseState::Unverified(_)) {
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
    let handle = app.handle().clone();
    let exit = tauri::async_runtime::spawn(async move { handle.cleanup_before_exit() });
    tauri::async_runtime::block_on(exit).unwrap();

    let requests: Vec<String> = requests.lock().unwrap().clone();
    assert_eq!(requests.last().unwrap(), "/v1/licenses/release");
}
