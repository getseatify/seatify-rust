use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use http::{Request, Response};
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339, macros::datetime};
use tokio::time::Instant;

use crate::{
    Device, LicenseFileAlgorithm, LicenseManager, LicenseManagerBuilder, LicenseStore, LicenseUser,
    StoreError, Transport, TransportFuture,
    clock::Clock,
    license_file::sha256_hex,
    stored_license::{StoredLicense, StoredLicenses},
    test_license_file::{encrypt_contents, sign_license_file},
    test_server::{Signing, TEST_KEY_ID, encoded_public_key, test_key, test_now},
};

pub(super) const LICENSE_KEY: &str = "ATLAS-7AB34-BAMJ7-SB9H4-QXJTT";
pub(super) const FINGERPRINT: &str = "test-fingerprint";
pub(super) const FILE_EXPIRES_AT: OffsetDateTime = datetime!(2027-02-14 08:00 UTC);
pub(super) const TRIAL_EXPIRES_AT: OffsetDateTime = datetime!(2027-01-29 08:00 UTC);

pub(super) const SECOND: Duration = Duration::from_secs(1);
pub(super) const MINUTE: Duration = Duration::from_secs(60);
pub(super) const HOUR: Duration = Duration::from_secs(3600);
pub(super) const DAY: Duration = Duration::from_secs(24 * 3600);

const FILE_KEY_ID: &str = "filekey000000001";

pub(super) fn test_user() -> LicenseUser {
    LicenseUser::new("user-42").email("anna@example.com")
}

pub(super) fn valid_answer() -> Value {
    json!({
        "valid": true,
        "status": "active",
        "expired": false,
        "reason": null,
        "license": {
            "id": "lic00000000000001",
            "name": "CIRRUS Team Floating Devices #0007",
            "expires_at": "2027-12-20T00:00:00Z",
            "activated_at": "2026-01-22T01:50:56Z",
        },
        "entitlements": [{ "code": "API_ACCESS", "name": "API Access" }],
        "limits": { "max_devices": 50, "max_seats": null, "max_processes": 4 },
        "device": { "id": "dev00000000000001", "expires_at": null },
        "heartbeat": { "required": false, "interval_seconds": null, "grace_seconds": null },
        "process": null,
        "process_heartbeat": { "tracked": false, "interval_seconds": null, "grace_seconds": null },
    })
}

/// It shows the same license as the default [`TestFile`].
pub(super) fn matching_answer() -> Value {
    let mut answer = valid_answer();
    answer["license"]["name"] = json!("ATLAS Perpetual Desktop #0016");
    answer["license"]["expires_at"] = json!("2027-06-01T00:00:00Z");
    answer["entitlements"] = json!([
        { "code": "API_ACCESS", "name": "API Access" },
        { "code": "AUDIT_LOG", "name": "Audit Log" },
    ]);
    answer["limits"] = json!({ "max_devices": 6, "max_seats": null, "max_processes": 1 });
    answer
}

pub(super) fn with_heartbeats(mut answer: Value) -> Value {
    answer["heartbeat"] =
        json!({ "required": true, "interval_seconds": 3600, "grace_seconds": 1800 });
    answer
}

pub(super) fn with_processes(mut answer: Value) -> Value {
    answer["process_heartbeat"] =
        json!({ "tracked": true, "interval_seconds": 300, "grace_seconds": null });
    answer
}

pub(super) fn with_trial(mut answer: Value, expires_at: &str) -> Value {
    answer["license"]["trial"] = json!(true);
    answer["license"]["expires_at"] = json!(expires_at);
    answer
}

pub(super) fn with_key(mut answer: Value) -> Value {
    answer["key"] = json!(LICENSE_KEY);
    answer
}

pub(super) fn refused(mut answer: Value, reason: &str) -> Value {
    answer["valid"] = json!(false);
    answer["reason"] = json!(reason);
    answer["entitlements"] = json!([]);
    answer
}

pub(super) fn suspended_answer() -> Value {
    let mut answer = refused(valid_answer(), "suspended");
    answer["status"] = json!("suspended");
    answer
}

pub(super) fn not_found_answer() -> Value {
    json!({
        "valid": false, "status": null, "expired": false, "reason": "license_not_found",
        "license": null, "entitlements": [], "limits": null, "device": null, "heartbeat": null,
        "process": null, "process_heartbeat": null,
    })
}

pub(super) fn trial_answer() -> Value {
    with_trial(valid_answer(), "2027-01-29T08:00:00Z")
}

pub(super) fn trial_ended_answer() -> Value {
    let mut answer = with_trial(refused(valid_answer(), "expired"), "2027-01-01T00:00:00Z");
    answer["status"] = json!("expired");
    answer["expired"] = json!(true);
    answer
}

pub(super) fn check_out_answer(license_file: &str) -> Value {
    json!({
        "valid": true,
        "reason": null,
        "certificate": license_file,
        "issued": "2027-01-15T08:00:00Z",
        "expires_at": "2027-02-14T08:00:00Z",
        "ttl": 2_592_000,
    })
}

pub(super) fn check_out_refused_answer(reason: &str) -> Value {
    json!({
        "valid": false, "reason": reason, "certificate": null, "issued": null, "expires_at": null, "ttl": null,
    })
}

/// Makes a license file the way the API does, so a test can change one part of the file.
pub(super) struct TestFile {
    pub(super) issued_at: OffsetDateTime,
    pub(super) expires_at: OffsetDateTime,
    pub(super) fingerprint: Option<&'static str>,
    pub(super) license_key: &'static str,
    pub(super) license_expires_at: OffsetDateTime,
    pub(super) trial: bool,
    pub(super) heartbeats: bool,
    pub(super) processes: Option<bool>,
    pub(super) strategy: &'static str,
    pub(super) grace_period_seconds: Option<u64>,
    pub(super) algorithm: LicenseFileAlgorithm,
}

impl Default for TestFile {
    fn default() -> Self {
        Self {
            issued_at: test_now(),
            expires_at: FILE_EXPIRES_AT,
            fingerprint: None,
            license_key: LICENSE_KEY,
            license_expires_at: datetime!(2027-06-01 00:00 UTC),
            trial: false,
            heartbeats: false,
            processes: None,
            strategy: "expire",
            grace_period_seconds: None,
            algorithm: LicenseFileAlgorithm::Plain,
        }
    }
}

impl TestFile {
    pub(super) fn trial() -> Self {
        Self {
            license_expires_at: TRIAL_EXPIRES_AT,
            trial: true,
            ..Self::default()
        }
    }

    pub(super) fn heartbeats() -> Self {
        Self {
            heartbeats: true,
            ..Self::default()
        }
    }

    pub(super) fn processes(is_tracked: bool) -> Self {
        Self {
            processes: Some(is_tracked),
            ..Self::default()
        }
    }

    pub(super) fn build(&self) -> String {
        let date = |date: OffsetDateTime| date.format(&Rfc3339).unwrap();
        let settings = |is_on: bool, name: &str, interval: u32, grace: Option<u32>| {
            json!({
                name: is_on,
                "interval_seconds": is_on.then_some(interval),
                "grace_seconds": grace.filter(|_| is_on),
            })
        };
        let hash = self.fingerprint.map(sha256_hex);
        let mut contents = json!({
            "meta": {
                "issued": date(self.issued_at),
                "expiry": date(self.expires_at),
                "ttl": 2_592_000,
                "scope": hash.as_ref().map(|hash| json!({ "fingerprint_hash": hash })),
            },
            "license": {
                "id": "lic00000000000001",
                "name": "ATLAS Perpetual Desktop #0016",
                "key_hash": sha256_hex(self.license_key),
                "expires_at": date(self.license_expires_at),
                "activated_at": "2026-01-29T01:41:17Z",
                "status": "active",
                "expired": false,
                "trial": self.trial,
            },
            "limits": { "max_devices": 6, "max_seats": null, "max_processes": 1 },
            "entitlements": [
                { "code": "API_ACCESS", "name": "API Access" },
                { "code": "AUDIT_LOG", "name": "Audit Log" },
            ],
            "heartbeat": settings(self.heartbeats, "required", 3600, Some(1800)),
            "expiration": { "strategy": self.strategy, "grace_period_seconds": self.grace_period_seconds },
        });
        // A file from an older License API does not have this field.
        if let Some(is_tracked) = self.processes {
            contents["process_heartbeat"] = settings(is_tracked, "tracked", 300, None);
        }

        let encoded = match self.algorithm {
            LicenseFileAlgorithm::Plain => STANDARD.encode(contents.to_string()),
            LicenseFileAlgorithm::Encrypted => {
                let hash = hash.unwrap_or_default();
                encrypt_contents(&contents, &format!("{}{hash}", self.license_key))
            }
        };
        sign_license_file(&encoded, self.algorithm, &test_key(2), FILE_KEY_ID)
    }
}

pub(super) fn license_file() -> String {
    TestFile::default().build()
}

pub(super) fn damaged_file() -> String {
    sign_license_file(
        "AAAA",
        LicenseFileAlgorithm::Plain,
        &test_key(3),
        FILE_KEY_ID,
    )
}

#[derive(Clone, Default)]
pub(super) struct MemoryStore(Arc<Mutex<MemoryValue>>);

#[derive(Default)]
struct MemoryValue {
    value: Option<Vec<u8>>,
    failing: HashSet<&'static str>,
}

impl MemoryStore {
    pub(super) fn set_value(&self, value: &str) {
        self.0.lock().unwrap().value = Some(value.into());
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.lock().unwrap().value.is_none()
    }

    pub(super) fn fail(&self, operation: &'static str) {
        self.0.lock().unwrap().failing.insert(operation);
    }

    pub(super) fn repair(&self) {
        self.0.lock().unwrap().failing.clear();
    }

    fn value_for(&self, operation: &str) -> Result<MutexGuard<'_, MemoryValue>, StoreError> {
        let value = self.0.lock().unwrap();
        if value.failing.contains(operation) {
            return Err("the test store fails".into());
        }
        Ok(value)
    }
}

impl LicenseStore for MemoryStore {
    fn load(&self) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.value_for("load")?.value.clone())
    }

    fn save(&self, value: &[u8]) -> Result<(), StoreError> {
        self.value_for("save")?.value = Some(value.to_vec());
        Ok(())
    }

    fn delete(&self) -> Result<(), StoreError> {
        self.value_for("delete")?.value = None;
        Ok(())
    }
}

// The time of a paused Tokio runtime passes only when a test waits. The offset is the change that the user made to
// the clock of the device.
#[derive(Clone)]
struct TestClock {
    started: Instant,
    offset: Arc<Mutex<time::Duration>>,
    slept: Arc<Mutex<Duration>>,
}

impl TestClock {
    fn real_time(&self) -> OffsetDateTime {
        test_now() + self.uptime()
    }
}

impl Clock for TestClock {
    fn now(&self) -> OffsetDateTime {
        self.real_time() + *self.offset.lock().unwrap()
    }

    fn uptime(&self) -> Duration {
        self.started.elapsed() + *self.slept.lock().unwrap()
    }
}

struct SentRequest {
    path: String,
    sent_at: Duration,
    body: Value,
}

#[derive(Default)]
struct Server {
    answers: HashMap<&'static str, Value>,
    delays: HashMap<&'static str, Duration>,
    limits: HashMap<&'static str, &'static str>,
    requests: Vec<SentRequest>,
    removes_signature: bool,
}

#[derive(Clone)]
struct TestTransport {
    server: Arc<Mutex<Server>>,
    clock: TestClock,
}

impl Transport for TestTransport {
    fn send(&self, request: Request<Vec<u8>>) -> TransportFuture<'_> {
        Box::pin(async move {
            let target = request.uri().path();
            let path = target
                .trim_start_matches("/v1/")
                .trim_start_matches("licenses/");
            let delay = {
                let mut server = self.server.lock().unwrap();
                server.requests.push(SentRequest {
                    path: path.to_owned(),
                    sent_at: self.clock.uptime(),
                    body: serde_json::from_slice(request.body())?,
                });
                server.delays.get(path).copied()
            };
            if let Some(delay) = delay {
                tokio::time::sleep(delay).await;
            }

            let server = self.server.lock().unwrap();
            if let Some(retry_after) = server.limits.get(path) {
                return Ok(Response::builder()
                    .status(429)
                    .header("retry-after", *retry_after)
                    .body(b"{}".to_vec())?);
            }
            let answer = server.answers.get(path).ok_or("the test has no network")?;
            let mut response = Signing {
                method: "post",
                target,
                date: self.clock.real_time(),
                nonce: request.headers()["seatify-nonce"].to_str()?.to_owned(),
                body: &answer.to_string(),
                ..Signing::ping()
            }
            .sign();
            if server.removes_signature {
                response.headers_mut().remove("seatify-signature");
            }
            Ok(response)
        })
    }
}

/// Each endpoint has its own answer, and a test can change an answer between two calls. An endpoint without an answer
/// has no network.
pub(super) struct Harness {
    pub(super) store: MemoryStore,
    pub(super) algorithm: Option<LicenseFileAlgorithm>,
    pub(super) refresh_interval: Duration,
    pub(super) retry_interval: Duration,
    server: Arc<Mutex<Server>>,
    clock: TestClock,
}

impl Harness {
    pub(super) fn new() -> Self {
        let harness = Self {
            store: MemoryStore::default(),
            algorithm: Some(LicenseFileAlgorithm::Plain),
            refresh_interval: 7 * DAY,
            retry_interval: HOUR,
            server: Arc::default(),
            clock: TestClock {
                started: Instant::now(),
                offset: Arc::default(),
                slept: Arc::default(),
            },
        };
        harness.answer("claim", valid_answer());
        harness.answer("validate", valid_answer());
        harness.answer("check-out", check_out_answer(&license_file()));
        harness.answer("release", json!({ "released": true, "reason": null }));
        harness
    }

    pub(super) fn builder(&self) -> LicenseManagerBuilder {
        let mut builder = LicenseManager::builder("prod000000000001", "sfy_pk_test")
            .signing_key(TEST_KEY_ID, encoded_public_key(&test_key(1)))
            .older_signing_key(FILE_KEY_ID, encoded_public_key(&test_key(2)))
            .base_url("https://license.seatify.test")
            .device(Device::new(FINGERPRINT))
            .omit_platform()
            .refresh_interval(self.refresh_interval)
            .retry_interval(self.retry_interval)
            .store(self.store.clone())
            .transport(TestTransport {
                server: self.server.clone(),
                clock: self.clock.clone(),
            });
        builder.algorithm = self.algorithm;
        builder.clock = Arc::new(self.clock.clone());
        builder
    }

    pub(super) fn manager(&self) -> LicenseManager {
        self.builder().build().unwrap()
    }

    pub(super) async fn started(&self) -> LicenseManager {
        let manager = self.manager();
        manager.start().await;
        manager
    }

    pub(super) fn answer(&self, path: &'static str, answer: Value) {
        self.server.lock().unwrap().answers.insert(path, answer);
    }

    pub(super) fn answer_only(&self, answers: impl IntoIterator<Item = (&'static str, Value)>) {
        self.server.lock().unwrap().answers = answers.into_iter().collect();
    }

    pub(super) fn go_offline(&self) {
        self.answer_only([]);
    }

    pub(super) fn cut_off(&self, path: &'static str) {
        self.server.lock().unwrap().answers.remove(path);
    }

    pub(super) fn delay(&self, path: &'static str, delay: Duration) {
        self.server.lock().unwrap().delays.insert(path, delay);
    }

    /// The endpoint answers with the status 429 and with this `Retry-After`.
    pub(super) fn limit(&self, path: &'static str, retry_after: &'static str) {
        self.server.lock().unwrap().limits.insert(path, retry_after);
    }

    pub(super) fn end_limits(&self) {
        self.server.lock().unwrap().limits.clear();
    }

    pub(super) fn remove_signatures(&self) {
        self.server.lock().unwrap().removes_signature = true;
    }

    pub(super) fn paths(&self) -> Vec<String> {
        let server = self.server.lock().unwrap();
        server
            .requests
            .iter()
            .map(|request| request.path.clone())
            .collect()
    }

    /// Each request with its time in seconds, such as "validate 3600".
    pub(super) fn requests(&self) -> Vec<String> {
        let server = self.server.lock().unwrap();
        server
            .requests
            .iter()
            .map(|request| format!("{} {}", request.path, request.sent_at.as_secs()))
            .collect()
    }

    pub(super) fn body(&self, request: usize) -> Value {
        self.server.lock().unwrap().requests[request].body.clone()
    }

    /// Changes only the clock of the device, as a user does.
    pub(super) fn set_clock(&self, date: OffsetDateTime) {
        *self.clock.offset.lock().unwrap() = date - self.clock.real_time();
    }

    /// Puts the device to sleep. The timers stop during this time.
    pub(super) fn sleep(&self, duration: Duration) {
        *self.clock.slept.lock().unwrap() += duration;
    }

    /// Waits until this time after the start of the test, and lets the work that is due at that time finish.
    pub(super) async fn wait_until(&self, uptime: Duration) {
        let end = uptime + Duration::from_millis(100);
        tokio::time::sleep(end.saturating_sub(self.clock.uptime())).await;
    }

    /// Lets the work in the background finish. It takes one millisecond of the test time.
    pub(super) async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    pub(super) async fn save(&self, change: impl FnOnce(&mut StoredLicense)) {
        let mut license = StoredLicense::new(LICENSE_KEY.to_owned(), Some(test_user()), test_now());
        change(&mut license);
        self.licenses().save(&license).await.unwrap();
    }

    pub(super) async fn save_file(&self, license_file: String) {
        self.save(|license| license.license_file = Some(license_file))
            .await;
    }

    pub(super) async fn stored(&self) -> StoredLicense {
        let license = self.licenses().load().await.unwrap();
        license.expect("No license is stored.")
    }

    fn licenses(&self) -> StoredLicenses {
        StoredLicenses(Arc::new(self.store.clone()))
    }
}
