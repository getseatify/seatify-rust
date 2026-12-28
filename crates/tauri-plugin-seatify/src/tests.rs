use std::{
    fs,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use seatify::{
    Device, LicenseManager, Transport, TransportError, TransportFuture,
    http::{Request, Response},
};
use serde_json::{Value, json};
use tauri::{
    App, Manager, WebviewWindow, WebviewWindowBuilder,
    ipc::{CallbackFn, InvokeBody},
    test::{INVOKE_KEY, MockRuntime, get_ipc_response, mock_builder, mock_context, noop_assets},
    utils::acl::ExecutionContext,
    webview::InvokeRequest,
};
use tempfile::TempDir;

use crate::{SeatifyExt, subscriptions::Subscriptions};

const PUBLIC_KEY: &str = "11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=";
const LICENSE_KEY: &str = "ATLAS-7AB34-BAMJ7-SB9H4-QXJTT";

type Answer = fn() -> Result<Response<Vec<u8>>, TransportError>;

struct TestTransport {
    answer: Answer,
    delay: Duration,
    requests: Arc<Mutex<Vec<Request<Vec<u8>>>>>,
}

impl Transport for TestTransport {
    fn send(&self, request: Request<Vec<u8>>) -> TransportFuture<'_> {
        self.requests.lock().unwrap().push(request);
        Box::pin(async {
            std::thread::sleep(self.delay);
            (self.answer)()
        })
    }
}

struct TestApp {
    app: App<MockRuntime>,
    window: WebviewWindow<MockRuntime>,
    requests: Arc<Mutex<Vec<Request<Vec<u8>>>>>,
    messages: mpsc::Receiver<(u32, Value)>,
    _store: TempDir,
}

impl TestApp {
    fn new(stored: Option<Value>, delay: Duration, answer: Answer) -> Self {
        let store = tempfile::tempdir().unwrap();
        if let Some(stored) = stored {
            let path = store.path().join("license.prod000000000001.json");
            fs::write(path, stored.to_string()).unwrap();
        }
        let requests = Arc::default();
        let manager = LicenseManager::builder("prod000000000001", "sfy_pk_test")
            .signing_key("testkey000000001", PUBLIC_KEY)
            .device(Device::new("test-fingerprint"))
            .store_dir(store.path())
            .transport(TestTransport {
                answer,
                delay,
                requests: Arc::clone(&requests),
            });

        let mut context = mock_context(noop_assets());
        for command in [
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
        ] {
            context
                .runtime_authority_mut()
                .__allow_command(format!("plugin:seatify|{command}"), ExecutionContext::Local);
        }
        let (sender, messages) = mpsc::channel();
        let sender = Mutex::new(sender);
        let app = mock_builder()
            .plugin(crate::init(manager))
            .channel_interceptor(move |_, channel, _, body| {
                let message = body.clone().deserialize().unwrap();
                sender.lock().unwrap().send((channel.0, message)).unwrap();
                true
            })
            .build(context)
            .unwrap();
        let window = WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();

        Self {
            app,
            window,
            requests,
            messages,
            _store: store,
        }
    }

    fn without_a_network(stored: Option<Value>) -> Self {
        Self::new(stored, Duration::ZERO, || {
            Err("the test has no network".into())
        })
    }

    fn call(&self, command: &str, arguments: Value) -> Result<Value, Value> {
        let url = if cfg!(windows) {
            "http://tauri.localhost"
        } else {
            "tauri://localhost"
        };
        let request = InvokeRequest {
            cmd: format!("plugin:seatify|{command}"),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: url.parse().unwrap(),
            body: InvokeBody::Json(arguments),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.to_owned(),
        };

        get_ipc_response(&self.window, request).map(|body| body.deserialize().unwrap())
    }

    fn subscribe(&self, channel: u32) {
        let channel = format!("__CHANNEL__:{channel}");
        self.call("subscribe", json!({ "channel": channel }))
            .unwrap();
    }

    /// The start runs in the background, so the first state can be `loading`.
    fn wait_for_state(&self, channel: u32, expected: &str) -> Value {
        loop {
            let (id, state) = self
                .messages
                .recv_timeout(Duration::from_secs(10))
                .expect("The state did not arrive.");
            if id == channel && state["type"] == expected {
                return state;
            }
        }
    }

    fn paths(&self) -> Vec<String> {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .map(|request| request.uri().path().to_owned())
            .collect()
    }
}

fn stored_license() -> Value {
    json!({
        "version": 1,
        "license_key": LICENSE_KEY,
        "user": { "external_ref": "user-42", "first_name": "Anna" },
        "latest_seen_at": "2026-01-15T08:00:00Z",
        "heartbeat_seconds": 20,
    })
}

#[test]
fn the_plugin_starts_the_manager_and_gives_each_state_to_the_page() {
    let test = TestApp::without_a_network(None);

    test.subscribe(7);

    let state = test.wait_for_state(7, "unlicensed");
    assert_eq!(
        state,
        json!({ "type": "unlicensed", "grantsAccess": false })
    );
    assert_eq!(test.call("get_state", json!({})).unwrap(), state);
    assert!(!test.app.seatify().state().grants_access());
}

#[test]
fn a_state_with_an_error_has_its_code_and_each_cause() {
    let test = TestApp::without_a_network(Some(stored_license()));

    test.subscribe(7);

    let state = test.wait_for_state(7, "unverified");
    assert_eq!(state["error"]["code"], "network");
    assert_eq!(
        state["error"]["message"],
        "the API cannot be reached: the test has no network"
    );
    assert!(!state.to_string().contains(LICENSE_KEY), "{state}");
}

#[test]
fn a_page_that_ended_its_subscription_gets_no_state() {
    let test = TestApp::without_a_network(None);
    for channel in [7, 8, 9] {
        test.subscribe(channel);
        test.wait_for_state(channel, "unlicensed");
    }

    test.call("unsubscribe", json!({ "channelId": 7 })).unwrap();
    test.app
        .state::<Subscriptions>()
        .show(&seatify::LicenseState::Loading);
    let channels: Vec<_> = test
        .messages
        .try_iter()
        .map(|(channel, _)| channel)
        .collect();
    assert_eq!(channels, [8, 9]);

    test.app.state::<Subscriptions>().remove_webview("main");
    test.app
        .state::<Subscriptions>()
        .show(&seatify::LicenseState::Unlicensed);
    assert_eq!(test.messages.try_iter().count(), 0);
}

#[test]
fn an_action_that_fails_gives_the_code_of_the_error() {
    let test = TestApp::new(None, Duration::ZERO, || {
        Ok(Response::builder()
            .status(429)
            .header("retry-after", "30")
            .body(Vec::new())?)
    });

    let activation = json!({ "licenseKey": LICENSE_KEY, "user": { "externalRef": "user-42" } });
    for (command, arguments) in [("activate", activation), ("start_trial", json!({}))] {
        let error = test.call(command, arguments).unwrap_err();

        assert_eq!(
            error,
            json!({
                "code": "rateLimited",
                "message": "there are too many requests",
                "retryAfterMs": 30_000,
            })
        );
    }
    test.call("refresh", json!({})).unwrap();
    test.call("release", json!({})).unwrap();

    let requests = test.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let body: Value = serde_json::from_slice(requests[0].body()).unwrap();
    assert_eq!(body["key"], LICENSE_KEY);
    assert_eq!(body["user"], json!({ "external_ref": "user-42" }));
}

#[test]
fn the_requests_name_the_plugin_and_the_version_of_the_app() {
    let test = TestApp::without_a_network(None);

    test.call("activate", json!({ "licenseKey": LICENSE_KEY }))
        .unwrap_err();

    let requests = test.requests.lock().unwrap();
    assert_eq!(
        requests[0].headers()["user-agent"],
        concat!("seatify-tauri/", env!("CARGO_PKG_VERSION"))
    );
    let body: Value = serde_json::from_slice(requests[0].body()).unwrap();
    // The version comes from the test context of Tauri.
    assert_eq!(body["app"]["version"], "0.1.0");
}

#[test]
fn the_license_key_needs_its_own_command() {
    let test = TestApp::without_a_network(Some(stored_license()));
    test.subscribe(7);
    test.wait_for_state(7, "unverified");

    assert_eq!(
        test.call("stored_license", json!({})).unwrap(),
        json!({
            "licenseKey": LICENSE_KEY,
            "user": { "externalRef": "user-42", "firstName": "Anna" },
        })
    );
    assert_eq!(
        test.call("update_headers", json!({})).unwrap(),
        json!({
            "seatify-license-key": LICENSE_KEY,
            "seatify-device-fingerprint": "test-fingerprint",
        })
    );
}

#[test]
fn the_return_of_the_network_runs_the_failed_work() {
    let test = TestApp::without_a_network(Some(stored_license()));
    test.subscribe(7);
    test.wait_for_state(7, "unverified");
    assert_eq!(test.paths(), ["/v1/licenses/validate"]);

    test.call("notify_network_available", json!({})).unwrap();

    let started = Instant::now();
    while test.paths().len() < 2 {
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(test.paths()[1], "/v1/licenses/validate");
}

#[test]
fn each_exit_releases_the_device() {
    let test = TestApp::without_a_network(Some(stored_license()));
    test.subscribe(7);
    test.wait_for_state(7, "unverified");

    test.app.cleanup_before_exit();

    assert_eq!(test.paths().last().unwrap(), "/v1/licenses/release");
}

#[test]
fn an_exit_on_a_thread_of_the_runtime_releases_the_device() {
    let test = TestApp::without_a_network(Some(stored_license()));
    test.subscribe(7);
    test.wait_for_state(7, "unverified");

    let app = test.app.handle().clone();
    let exit = tauri::async_runtime::spawn(async move { app.cleanup_before_exit() });
    tauri::async_runtime::block_on(exit).unwrap();

    assert_eq!(test.paths().last().unwrap(), "/v1/licenses/release");
}

#[test]
fn an_exit_does_not_wait_longer_than_two_seconds() {
    let test = TestApp::new(Some(stored_license()), Duration::from_secs(5), || {
        Err("the test has no network".into())
    });
    std::thread::sleep(Duration::from_millis(200));
    let started = Instant::now();

    test.app.cleanup_before_exit();

    let elapsed = started.elapsed();
    assert!(
        (Duration::from_millis(1900)..Duration::from_secs(4)).contains(&elapsed),
        "{elapsed:?}"
    );
}

#[test]
fn an_app_with_an_invalid_configuration_does_not_start() {
    let manager = LicenseManager::builder("prod000000000001", "sfy_pk_test")
        .signing_key("testkey000000001", "not a key");

    let result = mock_builder()
        .plugin(crate::init(manager))
        .build(mock_context(noop_assets()));

    let error = result.expect_err("The app started.").to_string();
    assert!(
        error.contains("the embedded signing key \"testkey000000001\" is not valid"),
        "{error}"
    );
}
