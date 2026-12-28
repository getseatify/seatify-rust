use super::*;

const SOON: Duration = Duration::from_secs(1800);
const SOON_TEXT: &str = "2027-01-15T08:30:00Z";
const SOON_DATE: OffsetDateTime = datetime!(2027-01-15 08:30 UTC);

const TRACKED_START: [&str; 4] = [
    "heartbeat 0",
    "processes/spawn 0",
    "validate 0",
    "check-out 0",
];

fn tracked_answer() -> Value {
    with_processes(with_heartbeats(valid_answer()))
}

fn not_claimed_answer() -> Value {
    with_processes(not_claimed_under_heartbeats())
}

fn process_limit_answer() -> Value {
    with_processes(with_heartbeats(refused(
        valid_answer(),
        "process_limit_reached",
    )))
}

fn matching(changes: Value) -> Value {
    let mut answer = matching_answer();
    for (name, value) in changes.as_object().unwrap() {
        answer["license"][name] = value.clone();
    }
    answer
}

fn expiring_answer() -> Value {
    matching(json!({ "expires_at": SOON_TEXT }))
}

fn expired_answer() -> Value {
    let mut answer = refused(expiring_answer(), "expired");
    answer["status"] = json!("expired");
    answer["expired"] = json!(true);
    answer
}

fn trial_limit_answer() -> Value {
    let mut answer = not_found_answer();
    answer["reason"] = json!("trial_limit_reached");
    answer["key"] = Value::Null;
    answer
}

fn encrypted_file() -> String {
    TestFile {
        algorithm: LicenseFileAlgorithm::Encrypted,
        ..TestFile::default()
    }
    .build()
}

fn expiring_file() -> TestFile {
    TestFile {
        license_expires_at: SOON_DATE,
        ..TestFile::default()
    }
}

/// A quarter of the lifetime of this file is already left.
fn file_for_renewal() -> String {
    TestFile {
        issued_at: datetime!(2027-01-14 10:00 UTC),
        expires_at: datetime!(2027-01-15 10:00 UTC),
        ..TestFile::default()
    }
    .build()
}

fn answer_tracked(h: &Harness) {
    for path in [
        "claim",
        "validate",
        "heartbeat",
        "processes/spawn",
        "processes/heartbeat",
    ] {
        h.answer(path, tracked_answer());
    }
    h.answer("processes/exit", json!({ "exited": true, "reason": null }));
}

fn answer_heartbeats(h: &Harness) {
    for path in ["claim", "validate", "heartbeat"] {
        h.answer(path, with_heartbeats(valid_answer()));
    }
}

fn end_leases(h: &Harness) {
    for path in ["heartbeat", "processes/heartbeat", "processes/spawn"] {
        h.answer(path, not_claimed_answer());
    }
}

async fn save_tracked(h: &Harness, license_file: Option<String>) {
    h.save(|license| {
        license.license_file = license_file;
        license.heartbeat_seconds = Some(3600);
        license.process_heartbeat_seconds = Some(300);
    })
    .await;
}

async fn save_with_heartbeats(h: &Harness, license_file: Option<String>) {
    h.save(|license| {
        license.license_file = license_file;
        license.heartbeat_seconds = Some(3600);
    })
    .await;
}

mod times {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn each_heartbeat_is_sent_a_tenth_of_its_interval_early_and_at_most_a_minute_early() {
        let h = Harness::new();
        answer_tracked(&h);
        save_tracked(&h, Some(license_file())).await;
        let _manager = h.started().await;

        h.wait_until(9 * MINUTE).await;
        assert_eq!(h.requests()[..4], TRACKED_START);
        assert_eq!(
            h.requests()[4..],
            ["processes/heartbeat 270", "processes/heartbeat 540"]
        );

        h.wait_until(59 * MINUTE).await;
        let mut requests = h.requests();
        requests.retain(|request| request.starts_with("heartbeat"));
        assert_eq!(requests, ["heartbeat 0", "heartbeat 3540"]);
    }

    // The new time of the device ends the license, and the schedule notices it within an hour.
    #[tokio::test(start_paused = true)]
    async fn the_schedule_reads_the_clock_at_least_once_an_hour() {
        let h = Harness::new();
        let file = TestFile {
            license_expires_at: datetime!(2027-01-20 00:00 UTC),
            ..TestFile::default()
        };
        h.save_file(file.build()).await;
        h.answer(
            "validate",
            matching(json!({ "expires_at": "2027-01-20T00:00:00Z" })),
        );
        let manager = h.started().await;
        h.wait_until(MINUTE).await;
        h.go_offline();

        h.set_clock(test_now() + 10 * DAY);
        h.wait_until(HOUR + SECOND).await;

        assert_eq!(h.requests(), ["validate 0", "validate 3600"]);
        assert_refused(&manager, "expired");
    }

    #[tokio::test(start_paused = true)]
    async fn the_latest_seen_time_is_stored_while_the_application_runs() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        h.answer("validate", matching_answer());
        let _manager = h.started().await;

        h.wait_until(5 * HOUR).await;

        let passed = h.stored().await.latest_seen_at - test_now();
        assert!(passed >= 5 * HOUR && passed < 5 * HOUR + SECOND);
    }

    #[tokio::test(start_paused = true)]
    async fn work_that_became_due_while_the_device_slept_runs_within_a_minute_after_the_wake() {
        let mut h = Harness::new();
        h.algorithm = None;
        answer_heartbeats(&h);
        save_with_heartbeats(&h, None).await;
        let _manager = h.started().await;
        h.wait_until(90 * SECOND).await;

        h.sleep(8 * HOUR);
        h.wait_until(8 * HOUR + 2 * MINUTE).await;

        assert_eq!(
            h.requests(),
            ["validate 0", "heartbeat 0", "heartbeat 28920"]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_license_is_validated_again_after_the_intervals_of_the_options() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.refresh_interval = 20 * SECOND;
        h.retry_interval = 5 * SECOND;
        h.save(|_| {}).await;
        let manager = h.started().await;
        h.wait_until(20 * SECOND).await;
        h.go_offline();

        h.wait_until(45 * SECOND).await;

        assert_eq!(
            h.requests(),
            ["validate 0", "validate 20", "validate 40", "validate 45"]
        );
        assert_matches!(manager.state(), LicenseState::Unverified(Error::Network(_)));
    }

    #[tokio::test(start_paused = true)]
    async fn the_default_intervals_are_seven_days_and_one_hour() {
        let h = Harness::new();
        h.save(|_| {}).await;
        let builder = h.builder();
        let manager = LicenseManagerBuilder {
            algorithm: None,
            refresh_interval: LicenseManager::builder("", "").refresh_interval,
            retry_interval: LicenseManager::builder("", "").retry_interval,
            ..builder
        }
        .build()
        .unwrap();
        manager.start().await;
        h.wait_until(7 * DAY).await;
        h.go_offline();

        h.wait_until(14 * DAY + HOUR).await;

        assert_eq!(
            h.requests(),
            [
                "validate 0",
                "validate 604800",
                "validate 1209600",
                "validate 1213200"
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_longest_intervals_do_not_overflow() {
        let mut h = Harness::new();
        h.refresh_interval = Duration::MAX;
        h.retry_interval = Duration::MAX;
        h.cut_off("check-out");
        let mut answer = expiring_answer();
        answer["status"] = json!("grace");
        h.answer("claim", answer.clone());
        h.answer("validate", answer);
        let manager = h.manager();
        manager.activate(activation()).await.unwrap();

        h.go_offline();
        manager.refresh().await.unwrap_err();
        h.wait_until(DAY).await;

        assert_eq!(h.requests(), ["claim 0", "check-out 0", "validate 0"]);
    }

    // The clock of the device was far ahead during one failed validation. The next try must not wait for that date.
    #[tokio::test(start_paused = true)]
    async fn a_clock_that_was_ahead_does_not_delay_the_next_try() {
        let h = Harness::new();
        h.save(|_| {}).await;
        h.go_offline();
        h.set_clock(test_now() + 30 * DAY);
        let manager = h.started().await;
        h.set_clock(test_now());
        h.answer("validate", valid_answer());

        h.wait_until(HOUR).await;

        assert_eq!(h.requests()[..2], ["validate 0", "validate 3600"]);
        licensed(&manager);
    }
}

mod expiry {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_running_trial_ends_at_its_expiry_without_a_request() {
        let h = Harness::new();
        let file = TestFile {
            trial: true,
            ..expiring_file()
        }
        .build();
        h.save(|license| {
            license.license_file = Some(file.clone());
            license.trial = true;
        })
        .await;
        h.answer(
            "validate",
            matching(json!({ "expires_at": SOON_TEXT, "trial": true })),
        );
        let manager = h.started().await;
        h.wait_until(SOON - SECOND).await;
        trial(&manager);

        h.wait_until(SOON).await;

        let license = trial_ended(&manager);
        assert_eq!(license.status, LicenseStatus::Expired);
        assert!(license.expired);
        assert_eq!(h.requests(), ["validate 0"]);

        h.answer("validate", trial_ended_answer());
        manager.refresh().await.unwrap();
        trial_ended(&manager);
    }

    #[tokio::test(start_paused = true)]
    async fn a_running_license_is_validated_again_at_its_expiry() {
        let h = Harness::new();
        h.save_file(expiring_file().build()).await;
        h.answer("validate", expiring_answer());
        let manager = h.started().await;
        h.wait_until(SOON - SECOND).await;
        licensed(&manager);

        h.answer("validate", expired_answer());
        h.wait_until(SOON).await;

        assert_refused(&manager, "expired");
        assert_eq!(h.requests(), ["validate 0", "validate 1800"]);
        assert_eq!(h.stored().await.license_file, None);
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_network_a_running_license_ends_at_the_end_of_its_grace_period() {
        let h = Harness::new();
        let file = TestFile {
            grace_period_seconds: Some(1200),
            ..expiring_file()
        };
        h.save_file(file.build()).await;
        h.answer("validate", expiring_answer());
        let manager = h.started().await;
        h.wait_until(SOON - SECOND).await;
        h.go_offline();

        h.wait_until(SOON + 20 * MINUTE - SECOND).await;
        assert_eq!(licensed(&manager).status, LicenseStatus::Grace);

        h.wait_until(SOON + 20 * MINUTE).await;
        assert_refused(&manager, "expired");
    }

    #[tokio::test(start_paused = true)]
    async fn a_license_that_keeps_access_is_validated_once_at_its_expiry() {
        let h = Harness::new();
        let file = TestFile {
            strategy: "keep_access",
            ..expiring_file()
        };
        h.save_file(file.build()).await;
        h.answer("validate", expiring_answer());
        let manager = h.started().await;
        h.wait_until(SOON - SECOND).await;

        let mut answer = expiring_answer();
        answer["status"] = json!("expired");
        answer["expired"] = json!(true);
        h.answer("validate", answer);
        h.wait_until(SOON + 5 * HOUR).await;

        let license = licensed(&manager);
        assert_eq!(license.status, LicenseStatus::Expired);
        assert!(license.expired);
        assert_eq!(h.requests(), ["validate 0", "validate 1800"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_grace_period_of_unknown_length_is_validated_again_after_the_retry_interval() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.retry_interval = 10 * MINUTE;
        h.save(|_| {}).await;
        let mut answer = matching(json!({ "expires_at": "2027-01-15T07:00:00Z" }));
        answer["status"] = json!("grace");
        h.answer("validate", answer);
        let manager = h.started().await;
        assert_eq!(licensed(&manager).status, LicenseStatus::Grace);

        h.wait_until(15 * MINUTE).await;
        h.answer("validate", expired_answer());
        h.wait_until(20 * MINUTE + SECOND).await;

        assert_refused(&manager, "expired");
        assert_eq!(
            h.requests(),
            ["validate 0", "validate 600", "validate 1200"]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_very_long_grace_period_does_not_overflow() {
        let h = Harness::new();
        let file = TestFile {
            license_expires_at: datetime!(2027-01-15 07:00 UTC),
            grace_period_seconds: Some(u64::MAX),
            ..TestFile::default()
        };
        h.save_file(file.build()).await;
        h.go_offline();

        assert_eq!(licensed(&h.started().await).status, LicenseStatus::Grace);
    }
}

mod retries {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_failed_heartbeat_is_sent_again_after_a_quarter_of_the_interval() {
        let h = Harness::new();
        save_with_heartbeats(&h, Some(license_file())).await;
        h.go_offline();
        let manager = h.started().await;
        h.wait_until(14 * MINUTE).await;
        assert_matches!(manager.state(), LicenseState::Unverified(Error::Network(_)));

        h.answer("heartbeat", with_heartbeats(valid_answer()));
        h.wait_until(15 * MINUTE).await;

        licensed(&manager);
        assert_eq!(h.requests(), ["heartbeat 0", "validate 0", "heartbeat 900"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refresh_without_a_network_sends_no_heartbeat_and_no_spawn() {
        let h = Harness::new();
        answer_tracked(&h);
        save_tracked(&h, Some(license_file())).await;
        let manager = h.started().await;
        h.wait_until(MINUTE).await;
        h.go_offline();

        manager.refresh().await.unwrap_err();
        h.settle().await;

        licensed(&manager);
        assert_eq!(h.requests()[..4], TRACKED_START);
        assert_eq!(h.requests()[4..], ["validate 60"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_heartbeat_that_is_due_waits_when_the_validation_has_no_network() {
        let mut h = Harness::new();
        h.refresh_interval = 59 * MINUTE;
        answer_heartbeats(&h);
        save_with_heartbeats(&h, Some(license_file())).await;
        let _manager = h.started().await;
        h.wait_until(MINUTE).await;
        h.go_offline();

        h.wait_until(75 * MINUTE).await;

        assert_eq!(
            h.requests(),
            [
                "heartbeat 0",
                "validate 0",
                "check-out 0",
                "validate 3540",
                "heartbeat 4440"
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn heartbeats_begin_when_a_refresh_shows_that_the_policy_requires_them() {
        let mut h = Harness::new();
        h.algorithm = None;
        answer_heartbeats(&h);
        h.answer("validate", valid_answer());
        h.save(|_| {}).await;
        let manager = h.started().await;
        h.wait_until(MINUTE).await;

        h.answer("validate", with_heartbeats(valid_answer()));
        manager.refresh().await.unwrap();
        h.wait_until(HOUR + SECOND).await;

        assert_eq!(
            h.requests(),
            [
                "validate 0",
                "validate 60",
                "heartbeat 60",
                "heartbeat 3600"
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_check_out_is_tried_again_after_the_retry_interval() {
        for first in ["claim 0", "start-trial 0", "validate 0"] {
            let mut h = Harness::new();
            h.retry_interval = 10 * MINUTE;
            h.answer("start-trial", with_key(trial_answer()));
            h.cut_off("check-out");
            let manager = h.manager();
            let mut file = license_file();
            match first {
                "claim 0" => manager.activate(activation()).await.unwrap(),
                "start-trial 0" => {
                    file = trial_file();
                    h.answer("validate", trial_answer());
                    let request = ManagedTrialRequest::new();
                    manager.start_trial(request).await.unwrap();
                }
                _ => {
                    h.save(|_| {}).await;
                    manager.start().await;
                }
            }
            h.answer("check-out", check_out_answer(&file));

            h.wait_until(HOUR).await;

            assert_eq!(
                h.requests(),
                [first, "check-out 0", "validate 600", "check-out 600"]
            );
            assert_eq!(h.stored().await.license_file, Some(file));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_policy_without_license_files_is_not_checked_out_again_after_the_retry_interval() {
        let mut h = Harness::new();
        h.retry_interval = 10 * MINUTE;
        h.save(|_| {}).await;
        h.answer(
            "check-out",
            check_out_refused_answer("offline_validation_not_enabled"),
        );
        let _manager = h.started().await;

        h.wait_until(5 * HOUR).await;

        assert_eq!(h.paths(), ["validate", "check-out"]);
    }

    // A new check-out gives the same file, so it must not run at each retry.
    #[tokio::test(start_paused = true)]
    async fn a_file_of_another_algorithm_is_not_checked_out_again_soon() {
        let h = Harness::new();
        h.save(|_| {}).await;
        h.answer("check-out", check_out_answer(&encrypted_file()));
        let manager = h.started().await;

        h.wait_until(6 * DAY).await;

        licensed(&manager);
        assert_matches!(manager.last_error(), Some(Error::InvalidLicenseFile));
        assert_eq!(h.paths(), ["validate", "check-out"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_file_that_cannot_be_renewed_is_tried_again_when_it_expires() {
        let h = Harness::new();
        h.save_file(file_for_renewal()).await;
        h.answer("validate", matching_answer());
        h.answer("check-out", check_out_answer(&encrypted_file()));
        let _manager = h.started().await;

        h.wait_until(2 * HOUR).await;

        assert_eq!(
            h.requests(),
            [
                "validate 0",
                "check-out 0",
                "validate 7200",
                "check-out 7200"
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_check_out_of_a_file_that_needs_renewal_is_tried_again() {
        let mut h = Harness::new();
        h.retry_interval = 10 * MINUTE;
        h.save_file(file_for_renewal()).await;
        h.answer("validate", matching_answer());
        h.cut_off("check-out");
        let _manager = h.started().await;

        h.wait_until(10 * MINUTE).await;

        assert_eq!(
            h.requests(),
            ["validate 0", "check-out 0", "validate 600", "check-out 600"]
        );
    }

    // An application often limits the time of its start. The validation then still finishes.
    #[tokio::test(start_paused = true)]
    async fn the_validation_runs_in_the_background_when_the_application_drops_a_start() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.save(|_| {}).await;
        h.delay("validate", 5 * SECOND);
        let manager = h.manager();

        timeout(3 * SECOND, manager.start()).await.unwrap_err();
        h.settle().await;
        assert_matches!(manager.state(), LicenseState::Unverified(Error::Network(_)));
        h.wait_until(8 * SECOND).await;

        licensed(&manager);
        assert_eq!(h.requests(), ["validate 0", "validate 3"]);
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_network_the_refresh_is_tried_again_when_the_file_expires() {
        let h = Harness::new();
        let file = TestFile {
            issued_at: datetime!(2027-01-14 08:00 UTC),
            expires_at: SOON_DATE,
            ..TestFile::default()
        };
        h.save_file(file.build()).await;
        h.go_offline();
        let manager = h.started().await;

        h.wait_until(SOON).await;
        licensed(&manager);
        h.wait_until(SOON + SECOND).await;

        assert_matches!(
            manager.state(),
            LicenseState::Unverified(Error::LicenseFileExpired { .. })
        );
    }

    // The request was sent before the file expired, and it failed after that time.
    #[tokio::test(start_paused = true)]
    async fn a_file_that_expires_during_a_failed_request_ends_the_access() {
        let h = Harness::new();
        let file = TestFile {
            issued_at: datetime!(2027-01-14 08:00 UTC),
            expires_at: test_now() + 5 * SECOND,
            ..TestFile::default()
        };
        h.save_file(file.build()).await;
        h.go_offline();
        h.delay("validate", 10 * SECOND);
        let manager = h.started().await;

        h.wait_until(25 * SECOND).await;

        assert_matches!(
            manager.state(),
            LicenseState::Unverified(Error::LicenseFileExpired { .. })
        );
    }
}

mod rate_limits {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_validation_is_sent_again_after_retry_after() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.save(|_| {}).await;
        h.limit("validate", "7200");
        let manager = h.started().await;
        assert_matches!(
            manager.state(),
            LicenseState::Unverified(Error::RateLimited { .. })
        );
        h.wait_until(HOUR).await;

        h.end_limits();
        h.wait_until(2 * HOUR).await;

        licensed(&manager);
        assert_eq!(h.requests(), ["validate 0", "validate 7200"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_validation_is_not_sent_early_at_the_expiry_of_the_license() {
        let h = Harness::new();
        let file = TestFile {
            grace_period_seconds: Some(18_000),
            ..expiring_file()
        };
        h.save_file(file.build()).await;
        h.limit("validate", "7200");
        let manager = h.started().await;

        h.wait_until(2 * HOUR).await;

        licensed(&manager);
        assert_eq!(h.requests(), ["validate 0", "validate 7200"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_long_retry_after_does_not_keep_the_access_after_the_end_of_the_file() {
        for retry_after in ["4294967295", "99999999999999999999999"] {
            let h = Harness::new();
            let file = TestFile {
                expires_at: datetime!(2027-01-15 18:00 UTC),
                ..TestFile::default()
            };
            h.save_file(file.build()).await;
            h.limit("validate", retry_after);
            let manager = h.started().await;
            licensed(&manager);

            h.wait_until(DAY).await;

            assert_matches!(
                manager.state(),
                LicenseState::Unverified(Error::LicenseFileExpired { .. })
            );
            assert_eq!(h.requests(), ["validate 0", "validate 86400"]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_heartbeat_is_sent_again_after_retry_after() {
        let h = Harness::new();
        save_with_heartbeats(&h, Some(license_file())).await;
        h.answer_only([("heartbeat", with_heartbeats(valid_answer()))]);
        h.limit("heartbeat", "7000");
        let manager = h.started().await;
        h.wait_until(HOUR + SECOND).await;

        h.end_limits();
        h.wait_until(7000 * SECOND).await;

        licensed(&manager);
        assert_eq!(
            h.requests(),
            [
                "heartbeat 0",
                "validate 0",
                "validate 3600",
                "heartbeat 7000"
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_heartbeat_that_waits_past_the_end_of_its_lease_ends_the_lease() {
        let h = Harness::new();
        answer_heartbeats(&h);
        save_with_heartbeats(&h, Some(license_file())).await;
        let manager = h.started().await;
        h.wait_until(MINUTE).await;
        h.limit("heartbeat", "7200");

        h.wait_until(90 * MINUTE - SECOND).await;
        licensed(&manager);
        h.wait_until(90 * MINUTE).await;

        assert_matches!(
            manager.state(),
            LicenseState::Unverified(Error::RateLimited { .. })
        );
        assert_eq!(
            h.requests(),
            ["heartbeat 0", "validate 0", "check-out 0", "heartbeat 3540"]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_lease_of_a_slow_claim_ends_by_itself_at_the_right_time() {
        let h = Harness::new();
        h.answer("claim", with_heartbeats(valid_answer()));
        h.limit("heartbeat", "72000");
        h.delay("claim", 10 * MINUTE);
        let manager = h.builder().timeout(HOUR).build().unwrap();
        manager.activate(activation()).await.unwrap();

        h.wait_until(90 * MINUTE - SECOND).await;
        licensed(&manager);
        h.wait_until(90 * MINUTE).await;

        assert_matches!(
            manager.state(),
            LicenseState::Unverified(Error::RateLimited { .. })
        );
    }
}

mod pending_trial {
    use super::*;

    async fn start_trial_offline(h: &Harness) -> LicenseManager {
        let manager = h.started().await;
        let request = ManagedTrialRequest::new().user(test_user());
        assert_matches!(manager.start_trial(request).await, Err(Error::Network(_)));
        assert_matches!(manager.state(), LicenseState::Unlicensed);
        assert!(manager.is_trial_start_pending());
        h.answer("start-trial", with_key(trial_answer()));
        h.answer("check-out", check_out_answer(&trial_file()));
        manager
    }

    #[tokio::test(start_paused = true)]
    async fn it_is_sent_again_after_the_retry_interval() {
        let mut h = Harness::new();
        h.retry_interval = 10 * MINUTE;
        let manager = start_trial_offline(&h).await;
        h.cut_off("start-trial");
        h.wait_until(15 * MINUTE).await;
        assert!(manager.is_trial_start_pending());

        h.answer("start-trial", with_key(trial_answer()));
        h.wait_until(20 * MINUTE).await;

        trial(&manager);
        assert_eq!(
            h.requests(),
            [
                "start-trial 0",
                "start-trial 600",
                "start-trial 1200",
                "check-out 1200"
            ]
        );
        assert!(!manager.is_trial_start_pending());
        assert_eq!(manager.stored_user(), Some(test_user()));
    }

    #[tokio::test(start_paused = true)]
    async fn it_runs_without_a_start_and_stays_pending_during_the_next_try() {
        let h = Harness::new();
        let manager = h.manager();
        let request = ManagedTrialRequest::new();
        manager.start_trial(request).await.unwrap_err();
        h.answer("start-trial", with_key(trial_answer()));
        h.delay("start-trial", 5 * SECOND);

        h.wait_until(HOUR + SECOND).await;
        assert!(manager.is_trial_start_pending());
        h.wait_until(HOUR + 6 * SECOND).await;

        trial(&manager);
        assert!(!manager.is_trial_start_pending());
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_ends_it() {
        let h = Harness::new();
        let manager = start_trial_offline(&h).await;
        h.answer("start-trial", trial_limit_answer());

        h.wait_until(10 * HOUR).await;

        assert!(!manager.is_trial_start_pending());
        assert_matches!(manager.state(), LicenseState::Unlicensed);
        assert!(h.store.is_empty());
        assert_eq!(h.requests(), ["start-trial 0", "start-trial 3600"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_trial_start_is_not_pending() {
        let h = Harness::new();
        h.answer("start-trial", trial_limit_answer());
        let manager = h.started().await;

        assert_matches!(
            manager.start_trial(ManagedTrialRequest::new()).await,
            Err(Error::LicenseRefused { .. })
        );

        assert!(!manager.is_trial_start_pending());
    }

    #[tokio::test(start_paused = true)]
    async fn it_waits_for_retry_after_and_for_at_most_one_day() {
        for (retry_after, seconds) in [("7200", 7200), ("99999999999999999999999", 86_400)] {
            let h = Harness::new();
            h.limit("start-trial", retry_after);
            let manager = h.started().await;
            assert_matches!(
                manager.start_trial(ManagedTrialRequest::new()).await,
                Err(Error::RateLimited { .. })
            );
            assert!(manager.is_trial_start_pending());

            h.wait_until(Duration::from_secs(seconds)).await;

            assert_eq!(
                h.requests(),
                ["start-trial 0".to_owned(), format!("start-trial {seconds}")]
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn another_call_ends_it() {
        for call in ["forget", "release", "stop", "activate", "import"] {
            let h = Harness::new();
            h.cut_off("claim");
            let manager = start_trial_offline(&h).await;

            let import = ImportLicenseRequest::new(LICENSE_KEY, "");
            let result = match call {
                "forget" => manager.forget().await,
                "release" => manager.release().await,
                "activate" => manager.activate(activation()).await,
                "import" => manager.import_license(import).await,
                _ => {
                    manager.stop().await;
                    Ok(())
                }
            };
            assert_eq!(result.is_err(), ["activate", "import"].contains(&call));
            h.wait_until(10 * HOUR).await;

            assert!(!manager.is_trial_start_pending());
            assert_matches!(manager.state(), LicenseState::Unlicensed);
            let paths = h.paths();
            let starts = paths.iter().filter(|path| *path == "start-trial");
            assert_eq!(starts.count(), 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_trial_start_that_the_application_drops_is_not_pending() {
        let h = Harness::new();
        h.answer("start-trial", with_key(trial_answer()));
        h.delay("start-trial", 10 * SECOND);
        let manager = h.started().await;

        timeout(SECOND, manager.start_trial(ManagedTrialRequest::new()))
            .await
            .unwrap_err();
        h.wait_until(10 * HOUR).await;

        assert!(!manager.is_trial_start_pending());
        assert_eq!(h.paths(), ["start-trial"]);
    }
}

mod file {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_validation_that_matches_a_recent_file_keeps_the_file() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        let mut answer = matching_answer();
        answer["entitlements"].as_array_mut().unwrap().reverse();
        h.answer("validate", answer);
        let manager = h.started().await;

        h.wait_until(HOUR).await;

        assert_eq!(h.paths(), ["validate"]);
        assert_eq!(h.stored().await.license_file, Some(license_file()));
        let license = licensed(&manager);
        assert_eq!(license.verified_at, test_now());
        assert_eq!(license.license_file_expires_at, Some(FILE_EXPIRES_AT));
    }

    #[tokio::test(start_paused = true)]
    async fn a_file_is_renewed_after_the_refresh_interval_and_at_a_quarter_of_its_lifetime() {
        for (expires_at, seconds) in [
            (FILE_EXPIRES_AT, 604_800),
            (datetime!(2027-01-16 08:00 UTC), 64_800),
        ] {
            let h = Harness::new();
            let file = TestFile {
                expires_at,
                ..TestFile::default()
            };
            h.save_file(file.build()).await;
            h.answer("validate", matching_answer());
            let _manager = h.started().await;

            h.wait_until(Duration::from_secs(seconds)).await;

            assert_eq!(
                h.requests(),
                [
                    "validate 0".to_owned(),
                    format!("validate {seconds}"),
                    format!("check-out {seconds}")
                ]
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_changed_license_needs_a_new_file() {
        let with = |name: &str, value: Value| {
            let mut answer = matching_answer();
            answer[name] = value;
            answer
        };
        for answer in [
            matching(json!({ "id": "lic00000000000002" })),
            matching(json!({ "name": "ATLAS Perpetual Desktop #0017" })),
            matching(json!({ "expires_at": "2027-07-01T00:00:00Z" })),
            matching(json!({ "expires_at": null })),
            matching(json!({ "trial": true })),
            with("entitlements", valid_answer()["entitlements"].clone()),
            with(
                "limits",
                json!({ "max_devices": 7, "max_seats": null, "max_processes": 1 }),
            ),
            with(
                "limits",
                json!({ "max_devices": null, "max_seats": null, "max_processes": 1 }),
            ),
        ] {
            let h = Harness::new();
            h.save_file(license_file()).await;
            h.answer("validate", answer);

            let _manager = h.started().await;
            h.settle().await;

            assert_eq!(h.paths(), ["validate", "check-out"]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_process_settings_are_compared() {
        let tracked = || with_processes(matching_answer());
        let changed = |name: &str, value: u32| {
            let mut answer = tracked();
            answer["process_heartbeat"][name] = json!(value);
            answer
        };
        let tracked_file = || TestFile::processes(true).build();
        for (file, answer, is_renewed) in [
            (tracked_file(), tracked(), false),
            (tracked_file(), changed("interval_seconds", 600), true),
            (tracked_file(), changed("grace_seconds", 60), true),
            (TestFile::processes(false).build(), matching_answer(), false),
            (license_file(), matching_answer(), false),
            (license_file(), tracked(), true),
        ] {
            let h = Harness::new();
            h.save_file(file).await;
            h.answer("validate", answer.clone());
            h.answer("processes/spawn", answer);

            let _manager = h.started().await;
            h.settle().await;

            let has_check_out = h.paths().iter().any(|path| path == "check-out");
            assert_eq!(has_check_out, is_renewed);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_policy_that_stops_requiring_heartbeats_gives_a_new_file() {
        let h = Harness::new();
        h.save_file(TestFile::heartbeats().build()).await;
        h.answer("validate", with_heartbeats(matching_answer()));
        h.answer("heartbeat", with_heartbeats(matching_answer()));
        let manager = h.started().await;
        h.wait_until(MINUTE).await;
        assert_eq!(h.paths(), ["heartbeat", "validate"]);

        h.answer("validate", matching_answer());
        h.answer(
            "heartbeat",
            refused(valid_answer(), "heartbeat_not_required"),
        );
        h.wait_until(5 * HOUR).await;
        licensed(&manager);
        assert_eq!(
            h.requests()[2..],
            ["heartbeat 3540", "validate 3541", "check-out 3541"]
        );

        manager.stop().await;
        h.go_offline();
        licensed(&h.started().await);
    }

    #[tokio::test(start_paused = true)]
    async fn a_policy_that_stops_tracking_processes_gives_a_new_file() {
        let h = Harness::new();
        h.save_file(TestFile::processes(true).build()).await;
        h.answer("validate", with_processes(matching_answer()));
        h.answer("processes/spawn", with_processes(matching_answer()));
        let manager = h.started().await;
        h.wait_until(MINUTE).await;
        assert_eq!(h.paths(), ["processes/spawn", "validate"]);

        h.answer("validate", matching_answer());
        h.answer(
            "check-out",
            check_out_answer(&TestFile::processes(false).build()),
        );
        h.answer(
            "processes/heartbeat",
            refused(valid_answer(), "process_tracking_not_enabled"),
        );
        h.wait_until(5 * HOUR).await;
        licensed(&manager);
        assert_eq!(
            h.requests()[2..],
            ["processes/heartbeat 270", "validate 271", "check-out 271"]
        );

        manager.stop().await;
        h.go_offline();
        licensed(&h.started().await);
    }
}

mod lost_leases {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_lost_lease_is_claimed_again_and_the_process_is_spawned_again() {
        let h = Harness::new();
        answer_tracked(&h);
        save_tracked(&h, Some(license_file())).await;
        let manager = h.started().await;
        h.wait_until(MINUTE).await;
        h.answer("processes/heartbeat", not_claimed_answer());

        h.wait_until(5 * MINUTE).await;

        licensed(&manager);
        assert_eq!(
            h.requests()[4..],
            [
                "processes/heartbeat 270",
                "claim 270",
                "processes/spawn 270"
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn after_an_earlier_network_failure_it_is_claimed_and_spawned_immediately() {
        let h = Harness::new();
        answer_tracked(&h);
        save_tracked(&h, Some(license_file())).await;
        let _manager = h.started().await;
        h.wait_until(MINUTE).await;
        h.cut_off("processes/heartbeat");
        h.wait_until(5 * MINUTE).await;
        h.answer("processes/heartbeat", not_claimed_answer());

        h.wait_until(6 * MINUTE).await;

        assert_eq!(
            h.requests()[4..],
            [
                "processes/heartbeat 270",
                "processes/heartbeat 345",
                "claim 345",
                "processes/spawn 345"
            ]
        );
    }

    // The device has no slot until the claim succeeds. A spawn without a slot must not look like a refusal.
    #[tokio::test(start_paused = true)]
    async fn a_failed_claim_is_tried_again() {
        for failure in ["offline", "rate limited", "unreadable"] {
            let h = Harness::new();
            answer_tracked(&h);
            save_tracked(&h, Some(license_file())).await;
            let manager = h.started().await;
            h.wait_until(MINUTE).await;
            end_leases(&h);
            match failure {
                "offline" => h.cut_off("claim"),
                "rate limited" => h.limit("claim", "900"),
                _ => h.answer("claim", json!({})),
            }

            h.wait_until(10 * MINUTE).await;
            assert_matches!(manager.state(), LicenseState::Unverified(_));
            assert_eq!(h.stored().await.license_file, Some(license_file()));

            h.end_limits();
            h.answer("claim", tracked_answer());
            h.answer("processes/spawn", tracked_answer());
            h.wait_until(1170 * SECOND).await;

            licensed(&manager);
            assert_eq!(
                h.requests()[4..],
                [
                    "processes/heartbeat 270",
                    "claim 270",
                    "heartbeat 1170",
                    "claim 1170",
                    "processes/spawn 1170"
                ]
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_heartbeat_no_second_claim_is_sent_before_the_retry() {
        for (is_limited, retry_at) in [(false, 900), (true, 1800)] {
            let mut h = Harness::new();
            h.algorithm = None;
            answer_tracked(&h);
            save_tracked(&h, None).await;
            end_leases(&h);
            if is_limited {
                h.limit("claim", "1800");
            } else {
                h.cut_off("claim");
            }
            let manager = h.started().await;
            h.wait_until(14 * MINUTE).await;
            assert_matches!(manager.state(), LicenseState::Unverified(_));
            assert_eq!(h.requests(), ["validate 0", "heartbeat 0", "claim 0"]);

            h.end_limits();
            h.answer("claim", tracked_answer());
            h.answer("processes/spawn", tracked_answer());
            h.wait_until(Duration::from_secs(retry_at)).await;

            licensed(&manager);
            assert_eq!(
                h.requests()[3..],
                ["heartbeat", "claim", "processes/spawn"]
                    .map(|request| format!("{request} {retry_at}"))
            );
        }
    }

    // The process heartbeat is due before the next try of the claim, and Seatify asked the manager to wait.
    #[tokio::test(start_paused = true)]
    async fn a_failed_claim_of_a_running_process_sends_no_process_request_before_the_retry() {
        let mut h = Harness::new();
        h.algorithm = None;
        answer_tracked(&h);
        save_tracked(&h, None).await;
        let _manager = h.started().await;
        h.wait_until(3525 * SECOND).await;
        let sent = h.paths().len();
        end_leases(&h);
        h.limit("claim", "1800");

        h.wait_until(80 * MINUTE).await;

        assert_eq!(h.paths()[sent..], ["heartbeat", "claim"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_claim_after_a_spawn_is_not_a_refusal() {
        let h = Harness::new();
        answer_tracked(&h);
        save_tracked(&h, Some(license_file())).await;
        h.answer("processes/spawn", not_claimed_answer());
        h.cut_off("claim");
        h.cut_off("validate");

        let manager = h.started().await;
        h.settle().await;

        assert_matches!(manager.state(), LicenseState::Unverified(Error::Network(_)));
        let stored = h.stored().await;
        assert_eq!(stored.license_file, Some(license_file()));
        assert_eq!(stored.refusal, None);
    }

    #[tokio::test(start_paused = true)]
    async fn without_heartbeats_a_released_device_is_not_claimed_again() {
        let h = Harness::new();
        h.save(|_| {}).await;
        h.answer("validate", refused(valid_answer(), "not_claimed"));
        let manager = h.started().await;

        h.wait_until(6 * DAY).await;

        assert_refused(&manager, "not_claimed");
        assert_eq!(h.paths(), ["validate"]);
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_network_the_license_is_kept_until_the_lease_ends() {
        let h = Harness::new();
        answer_heartbeats(&h);
        save_with_heartbeats(&h, Some(license_file())).await;
        let manager = h.started().await;
        h.wait_until(MINUTE).await;
        h.go_offline();

        h.wait_until(90 * MINUTE - SECOND).await;
        licensed(&manager);
        h.wait_until(90 * MINUTE).await;
        assert_matches!(manager.state(), LicenseState::Unverified(Error::Network(_)));

        h.answer("heartbeat", with_heartbeats(valid_answer()));
        h.wait_until(104 * MINUTE).await;

        licensed(&manager);
        assert_eq!(
            h.requests()[3..],
            [
                "heartbeat 3540",
                "heartbeat 4440",
                "heartbeat 5340",
                "heartbeat 6240"
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_heartbeats_end_when_the_license_file_has_expired() {
        let h = Harness::new();
        let file = TestFile {
            issued_at: datetime!(2027-01-14 08:00 UTC),
            expires_at: test_now() + 10 * MINUTE,
            ..TestFile::default()
        };
        save_with_heartbeats(&h, Some(file.build())).await;
        h.go_offline();
        let manager = h.started().await;

        h.wait_until(50 * MINUTE).await;

        assert_matches!(
            manager.state(),
            LicenseState::Unverified(Error::LicenseFileExpired { .. })
        );
        assert_eq!(h.requests(), ["heartbeat 0", "validate 0", "validate 601"]);
    }
}

mod heartbeats_and_processes {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_refused_heartbeat_is_a_refusal() {
        let h = Harness::new();
        answer_tracked(&h);
        save_tracked(&h, Some(license_file())).await;
        h.answer("heartbeat", suspended_answer());
        h.answer("validate", suspended_answer());

        let manager = h.started().await;

        assert_refused(&manager, "suspended");
        assert_eq!(h.paths()[0], "heartbeat");
        assert_eq!(h.stored().await.license_file, None);
    }

    #[tokio::test(start_paused = true)]
    async fn the_reason_heartbeat_not_required_stops_the_heartbeats() {
        let h = Harness::new();
        save_tracked(&h, Some(license_file())).await;
        h.answer(
            "heartbeat",
            refused(valid_answer(), "heartbeat_not_required"),
        );
        let manager = h.started().await;

        h.wait_until(5 * HOUR).await;

        licensed(&manager);
        assert_eq!(h.paths(), ["heartbeat", "validate", "check-out"]);
        let stored = h.stored().await;
        assert_eq!(stored.heartbeat_seconds, None);
        assert_eq!(stored.process_heartbeat_seconds, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_process_limit_is_tried_again_after_the_retry_interval() {
        let mut h = Harness::new();
        h.retry_interval = 10 * MINUTE;
        answer_tracked(&h);
        save_tracked(&h, Some(license_file())).await;
        h.answer("processes/spawn", process_limit_answer());
        let manager = h.started().await;
        h.wait_until(9 * MINUTE).await;
        assert_refused(&manager, "process_limit_reached");
        assert_eq!(h.stored().await.license_file, Some(license_file()));

        h.answer("processes/spawn", tracked_answer());
        h.wait_until(10 * MINUTE).await;

        licensed(&manager);
        assert_eq!(h.requests()[..4], TRACKED_START);
        assert_eq!(h.requests()[4..], ["processes/spawn 600"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refresh_spawns_again_after_the_process_limit() {
        let h = Harness::new();
        answer_tracked(&h);
        save_tracked(&h, Some(license_file())).await;
        h.answer("processes/spawn", process_limit_answer());
        let manager = h.started().await;
        h.wait_until(MINUTE).await;
        h.answer("processes/spawn", tracked_answer());

        manager.refresh().await.unwrap();

        licensed(&manager);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refresh_without_a_network_keeps_the_process_limit_until_the_next_spawn() {
        let h = Harness::new();
        answer_tracked(&h);
        save_tracked(&h, Some(license_file())).await;
        h.answer("processes/spawn", process_limit_answer());
        let manager = h.started().await;
        h.wait_until(MINUTE).await;
        h.cut_off("validate");

        manager.refresh().await.unwrap_err();
        h.wait_until(2 * MINUTE).await;
        assert_refused(&manager, "process_limit_reached");
        h.answer("processes/spawn", tracked_answer());
        h.wait_until(136 * SECOND).await;

        licensed(&manager);
        assert_eq!(h.requests()[4..], ["validate 60", "processes/spawn 135"]);
    }
}

mod the_return_of_the_network {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_validation_that_failed_on_the_network_runs_immediately() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.save(|_| {}).await;
        h.go_offline();
        let manager = h.started().await;
        assert_matches!(manager.state(), LicenseState::Unverified(Error::Network(_)));
        h.wait_until(MINUTE).await;

        h.answer("validate", valid_answer());
        manager.notify_network_available().await;
        h.settle().await;

        licensed(&manager);
        assert_eq!(h.requests(), ["validate 0", "validate 60"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_check_out_that_failed_on_the_network_runs_immediately() {
        let h = Harness::new();
        h.save(|_| {}).await;
        h.cut_off("check-out");
        let manager = h.started().await;
        h.wait_until(MINUTE).await;

        h.answer("check-out", check_out_answer(&license_file()));
        manager.notify_network_available().await;
        h.settle().await;

        assert_eq!(
            h.requests(),
            ["validate 0", "check-out 0", "validate 60", "check-out 60"]
        );
        assert_eq!(h.stored().await.license_file, Some(license_file()));
    }

    #[tokio::test(start_paused = true)]
    async fn a_heartbeat_and_a_spawn_that_failed_on_the_network_run_immediately() {
        let h = Harness::new();
        save_tracked(&h, Some(license_file())).await;
        h.go_offline();
        let manager = h.started().await;
        h.wait_until(MINUTE).await;
        assert_matches!(manager.state(), LicenseState::Unverified(Error::Network(_)));
        let sent = h.paths().len();

        answer_tracked(&h);
        h.answer("check-out", check_out_answer(&license_file()));
        manager.notify_network_available().await;
        h.settle().await;

        licensed(&manager);
        let mut paths = h.paths().split_off(sent);
        paths.sort();
        assert_eq!(
            paths,
            ["check-out", "heartbeat", "processes/spawn", "validate"]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_claim_that_failed_after_a_lost_lease_runs_immediately_and_spawns_the_process() {
        let h = Harness::new();
        answer_tracked(&h);
        save_tracked(&h, Some(license_file())).await;
        let manager = h.started().await;
        end_leases(&h);
        h.cut_off("claim");
        h.wait_until(270 * SECOND).await;
        assert_eq!(h.paths()[4..], ["processes/heartbeat", "claim"]);

        h.answer("claim", tracked_answer());
        h.answer("processes/spawn", tracked_answer());
        h.wait_until(280 * SECOND).await;
        manager.notify_network_available().await;
        h.settle().await;

        licensed(&manager);
        assert_eq!(h.paths()[6..], ["heartbeat", "claim", "processes/spawn"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_validation_that_waits_for_retry_after_keeps_its_time() {
        let h = Harness::new();
        h.save(|_| {}).await;
        h.limit("validate", "7200");
        let manager = h.started().await;
        h.wait_until(MINUTE).await;

        manager.notify_network_available().await;
        h.wait_until(2 * HOUR).await;

        assert_eq!(h.requests(), ["validate 0", "validate 7200"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_heartbeat_that_was_already_sent_again_is_not_sent_early() {
        let h = Harness::new();
        answer_heartbeats(&h);
        h.answer(
            "check-out",
            check_out_answer(&TestFile::heartbeats().build()),
        );
        save_with_heartbeats(&h, None).await;
        h.cut_off("heartbeat");
        let manager = h.started().await;
        h.answer("heartbeat", with_heartbeats(valid_answer()));
        h.wait_until(15 * MINUTE).await;
        let sent = h.requests();
        assert_eq!(sent.last().unwrap(), "heartbeat 900");

        manager.notify_network_available().await;
        h.settle().await;

        assert_eq!(h.requests(), sent);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failure_that_a_request_still_waits_for_is_tried_again_too() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.save(|_| {}).await;
        h.go_offline();
        h.delay("validate", 5 * SECOND);
        let manager = h.manager();

        tokio::join!(manager.start(), async {
            h.wait_until(SECOND).await;
            manager.notify_network_available().await;
        });
        h.answer("validate", valid_answer());
        h.wait_until(10 * SECOND).await;

        licensed(&manager);
        assert_eq!(h.requests(), ["validate 0", "validate 5"]);
    }
}

mod the_return_of_the_user {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn work_that_became_due_while_the_device_slept_runs_immediately() {
        let h = Harness::new();
        answer_heartbeats(&h);
        save_with_heartbeats(&h, None).await;
        let manager = h.started().await;
        h.settle().await;
        let sent = h.paths().len();

        h.sleep(8 * HOUR);
        manager.notify_active().await;
        h.settle().await;

        licensed(&manager);
        assert_eq!(h.paths()[sent..], ["heartbeat"]);
    }

    #[tokio::test(start_paused = true)]
    async fn work_that_is_not_due_keeps_its_time() {
        let h = Harness::new();
        h.save(|_| {}).await;
        let manager = h.started().await;
        let sent = h.requests();
        h.wait_until(MINUTE).await;

        manager.notify_active().await;
        h.settle().await;

        assert_eq!(h.requests(), sent);
    }

    #[tokio::test(start_paused = true)]
    async fn a_process_limit_is_tried_again() {
        let h = Harness::new();
        answer_tracked(&h);
        save_tracked(&h, Some(license_file())).await;
        h.answer("processes/spawn", process_limit_answer());
        let manager = h.started().await;
        h.wait_until(MINUTE).await;
        assert_refused(&manager, "process_limit_reached");

        h.answer("processes/spawn", tracked_answer());
        manager.notify_active().await;
        h.settle().await;

        licensed(&manager);
        assert_eq!(h.requests().last().unwrap(), "processes/spawn 60");
    }
}

mod both_notices {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_pending_trial_start_is_sent_again() {
        for is_network in [true, false] {
            let h = Harness::new();
            h.go_offline();
            let manager = h.started().await;
            manager
                .start_trial(ManagedTrialRequest::new())
                .await
                .unwrap_err();
            h.wait_until(MINUTE).await;

            h.answer("start-trial", with_key(trial_answer()));
            h.answer("check-out", check_out_answer(&TestFile::trial().build()));
            if is_network {
                manager.notify_network_available().await;
            } else {
                manager.notify_active().await;
            }
            h.settle().await;

            trial(&manager);
            assert!(!manager.is_trial_start_pending());
            assert_eq!(
                h.requests(),
                ["start-trial 0", "start-trial 60", "check-out 60"]
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_trial_start_that_waits_for_retry_after_keeps_its_time() {
        let h = Harness::new();
        h.limit("start-trial", "7200");
        let manager = h.started().await;
        manager
            .start_trial(ManagedTrialRequest::new())
            .await
            .unwrap_err();

        manager.notify_network_available().await;
        manager.notify_active().await;
        h.wait_until(MINUTE).await;

        assert_eq!(h.requests(), ["start-trial 0"]);
    }

    #[tokio::test(start_paused = true)]
    async fn they_have_no_effect_before_the_start_and_after_the_stop() {
        let h = Harness::new();
        h.save(|_| {}).await;
        h.go_offline();
        let manager = h.manager();
        manager.notify_network_available().await;
        manager.notify_active().await;
        h.wait_until(MINUTE).await;
        assert!(h.requests().is_empty());
        assert_matches!(manager.state(), LicenseState::Loading);

        manager.start().await;
        manager.stop().await;
        manager.notify_network_available().await;
        manager.notify_active().await;
        h.wait_until(2 * MINUTE).await;

        assert_eq!(h.requests(), ["validate 60"]);
    }
}

mod end {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_stop_ends_the_schedule() {
        let h = Harness::new();
        answer_tracked(&h);
        save_tracked(&h, Some(license_file())).await;
        let manager = h.started().await;
        h.wait_until(MINUTE).await;

        manager.stop().await;
        h.wait_until(10 * DAY).await;

        assert_eq!(h.requests()[..4], TRACKED_START);
        assert_eq!(h.requests()[4..], ["release 60"]);
        licensed(&manager);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_during_a_heartbeat_that_takes_too_long_keeps_the_state() {
        let mut h = Harness::new();
        h.algorithm = None;
        answer_heartbeats(&h);
        save_with_heartbeats(&h, None).await;
        let manager = h.builder().timeout(HOUR).build().unwrap();
        manager.start().await;
        h.delay("heartbeat", HOUR);
        h.wait_until(91 * MINUTE).await;
        let started = Instant::now();

        manager.stop().await;

        assert_eq!(started.elapsed(), 2 * SECOND);
        licensed(&manager);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_during_a_call_of_the_application_still_ends_the_schedule() {
        let h = Harness::new();
        answer_tracked(&h);
        h.delay("claim", MINUTE);
        let manager = h.builder().timeout(HOUR).build().unwrap();
        let started = Instant::now();

        let (activation, ()) = tokio::join!(manager.activate(activation()), async {
            manager.stop().await;
            assert_eq!(started.elapsed(), 3 * SECOND);
        });
        activation.unwrap();
        h.wait_until(10 * DAY).await;

        assert_eq!(h.paths(), ["claim", "check-out", "processes/spawn"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_start_after_a_stop_runs_the_schedule_again() {
        let mut h = Harness::new();
        h.algorithm = None;
        answer_heartbeats(&h);
        save_with_heartbeats(&h, None).await;
        let manager = h.started().await;
        manager.stop().await;
        h.answer("validate", not_claimed_under_heartbeats());

        manager.start().await;
        h.wait_until(HOUR).await;

        licensed(&manager);
        assert_eq!(
            h.requests(),
            [
                "validate 0",
                "heartbeat 0",
                "release 0",
                "validate 0",
                "claim 0",
                "heartbeat 3540"
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_refresh_after_a_stop_does_not_run_the_schedule() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.save(|_| {}).await;
        let manager = h.started().await;
        manager.stop().await;

        manager.refresh().await.unwrap();
        h.wait_until(30 * DAY).await;

        assert_eq!(h.paths(), ["validate", "validate"]);
    }

    #[tokio::test(start_paused = true)]
    async fn forget_ends_the_work_of_the_forgotten_license() {
        let h = Harness::new();
        answer_tracked(&h);
        save_tracked(&h, Some(license_file())).await;
        let manager = h.started().await;
        h.wait_until(MINUTE).await;

        manager.forget().await.unwrap();
        h.wait_until(30 * DAY).await;

        assert_matches!(manager.state(), LicenseState::Unlicensed);
        assert_eq!(h.requests(), TRACKED_START);
    }

    #[tokio::test(start_paused = true)]
    async fn a_dropped_manager_ends_the_schedule_and_the_updates() {
        let h = Harness::new();
        answer_tracked(&h);
        save_tracked(&h, Some(license_file())).await;
        let manager = h.started().await;
        let mut updates = manager.updates();
        h.wait_until(MINUTE).await;

        drop(manager);
        h.wait_until(10 * DAY).await;

        assert_eq!(h.requests(), TRACKED_START);
        while updates.next().await.is_some() {}
    }

    #[tokio::test(start_paused = true)]
    async fn a_manager_that_is_dropped_during_its_work_ends_the_schedule() {
        let h = Harness::new();
        answer_tracked(&h);
        save_tracked(&h, Some(license_file())).await;
        h.delay("validate", 5 * SECOND);
        let manager = h.started().await;
        h.wait_until(SECOND).await;

        drop(manager);
        h.wait_until(10 * DAY).await;

        assert_eq!(h.requests()[2..], ["validate 0", "check-out 5"]);
    }
}
