use std::sync::Mutex as StdMutex;

use serde_json::{Value, json};
use time::macros::datetime;

use super::{harness::*, *};
use crate::{
    LicenseReason, LicenseStatus, ManagedLicense, StoreError, stored_license::StoredLicense,
    test_server::test_now,
};

#[track_caller]
fn licensed(manager: &LicenseManager) -> ManagedLicense {
    match manager.state() {
        LicenseState::Licensed(license) => license,
        state => panic!("The state is {state:?}."),
    }
}

#[track_caller]
fn trial(manager: &LicenseManager) -> ManagedLicense {
    match manager.state() {
        LicenseState::Trial(license) => license,
        state => panic!("The state is {state:?}."),
    }
}

#[track_caller]
fn trial_ended(manager: &LicenseManager) -> ManagedLicense {
    match manager.state() {
        LicenseState::TrialEnded(license) => license,
        state => panic!("The state is {state:?}."),
    }
}

#[track_caller]
fn assert_refused(manager: &LicenseManager, expected: &str) {
    match manager.state() {
        LicenseState::Refused { reason, .. } if reason.as_str() == expected => {}
        state => panic!("The state is {state:?} and not {expected}."),
    }
}

macro_rules! assert_matches {
    ($value:expr, $pattern:pat $(if $guard:expr)?) => {
        match $value {
            $pattern $(if $guard)? => {}
            value => panic!("The value is {value:?}."),
        }
    };
}

mod schedule;

fn activation() -> ActivateRequest {
    ActivateRequest::new(LICENSE_KEY)
}

fn type_of(state: &LicenseState) -> &'static str {
    match state {
        LicenseState::Loading => "loading",
        LicenseState::Unlicensed => "unlicensed",
        LicenseState::Licensed(_) => "licensed",
        LicenseState::Trial(_) => "trial",
        LicenseState::TrialEnded(_) => "trial_ended",
        LicenseState::Refused { .. } => "refused",
        LicenseState::Unverified(_) => "unverified",
        LicenseState::StorageUnavailable(_) => "storage_unavailable",
    }
}

fn received_types(updates: &mut StateUpdates) -> Vec<&'static str> {
    std::iter::from_fn(|| updates.0.try_recv().ok())
        .map(|state| type_of(&state))
        .collect()
}

fn not_claimed_under_heartbeats() -> Value {
    with_heartbeats(refused(valid_answer(), "not_claimed"))
}

fn trial_file() -> String {
    TestFile::trial().build()
}

mod options {
    use super::*;

    #[tokio::test]
    async fn a_missing_product_id_and_a_missing_key_are_errors() {
        assert_matches!(
            LicenseManager::builder("", "sfy_pk_test").build(),
            Err(Error::MissingProductId)
        );
        assert_matches!(
            LicenseManager::builder("prod000000000001", "sfy_pk_test").build(),
            Err(Error::InvalidSigningKey { .. })
        );
    }

    #[tokio::test]
    async fn an_interval_of_zero_is_an_error() {
        for change in [
            LicenseManagerBuilder::refresh_interval,
            LicenseManagerBuilder::retry_interval,
        ] {
            let builder = change(Harness::new().builder(), Duration::ZERO);

            assert_matches!(builder.build(), Err(Error::InvalidInterval));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_stops_waiting_after_15_seconds() {
        let h = Harness::new();
        h.delay("claim", HOUR);
        let started = Instant::now();

        let result = h.manager().activate(activation()).await;

        assert_matches!(result, Err(Error::Network(_)));
        assert_eq!(started.elapsed(), 15 * SECOND);
    }

    #[test]
    fn the_calls_can_move_between_threads() {
        fn is_send(_: impl Send) {}
        fn check(manager: LicenseManager, mut updates: StateUpdates) {
            is_send(manager.start());
            is_send(manager.activate(activation()));
            is_send(manager.start_trial(ManagedTrialRequest::new()));
            is_send(manager.import_license(ImportLicenseRequest::new("", "")));
            is_send(manager.refresh());
            is_send(manager.release());
            is_send(manager.forget());
            is_send(manager.stop());
            is_send(manager.notify_network_available());
            is_send(manager.notify_active());
            is_send(updates.next());
            is_send(manager);
        }
        let _ = check;
    }

    #[tokio::test]
    async fn the_license_is_stored_in_the_folder_of_the_options() {
        let h = Harness::new();
        let folder = std::env::temp_dir().join(format!("seatify-manager-{}", std::process::id()));
        let store_dir = folder.join("service");
        let mut builder = h.builder().store_dir(&store_dir);
        builder.store = None;

        builder
            .build()
            .unwrap()
            .activate(activation())
            .await
            .unwrap();

        assert!(store_dir.join("license.prod000000000001.json").is_file());
        std::fs::remove_dir_all(folder).unwrap();
    }
}

mod start {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn without_a_stored_license_the_state_is_unlicensed() {
        let h = Harness::new();
        let manager = h.manager();
        assert_matches!(manager.state(), LicenseState::Loading);

        manager.start().await;

        assert_matches!(manager.state(), LicenseState::Unlicensed);
        assert!(h.paths().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_valid_stored_file_grants_access_without_the_network() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        h.go_offline();
        h.set_clock(test_now() + DAY);

        let license = licensed(&h.started().await);

        assert_eq!(license.license_key, LICENSE_KEY);
        assert_eq!(license.user, Some(test_user()));
        assert_eq!(license.name.unwrap(), "ATLAS Perpetual Desktop #0016");
        assert_eq!(license.verified_at, test_now());
        assert_eq!(license.license_file_expires_at, Some(FILE_EXPIRES_AT));
        let codes: Vec<_> = license
            .entitlements
            .iter()
            .map(|e| e.code.as_str())
            .collect();
        assert_eq!(codes, ["API_ACCESS", "AUDIT_LOG"]);
        assert_eq!(h.stored().await.latest_seen_at, test_now() + DAY);
    }

    #[tokio::test(start_paused = true)]
    async fn a_start_from_a_valid_file_validates_in_the_background() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        h.answer("validate", suspended_answer());
        h.delay("validate", SECOND);

        let manager = h.started().await;

        licensed(&manager);
        tokio::time::sleep(2 * SECOND).await;
        assert_refused(&manager, "suspended");
        assert_eq!(h.paths(), ["validate"]);
        assert_eq!(h.stored().await.license_file, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_has_the_license_of_the_answer() {
        let h = Harness::new();
        h.save(|_| {}).await;
        h.answer("validate", suspended_answer());
        let manager = h.started().await;

        assert_refused(&manager, "suspended");
        assert!(!manager.state().grants_access());
        let license = manager.state().license().cloned().unwrap();
        assert_eq!(license.id, "lic00000000000001");
        assert_eq!(license.status, LicenseStatus::Suspended);
        assert_eq!(license.license_key, LICENSE_KEY);
        assert_eq!(license.user, Some(test_user()));
        assert_eq!(license.verified_at, test_now());
        assert_eq!(license.license_file_expires_at, None);

        h.answer("validate", not_found_answer());
        manager.refresh().await.unwrap();
        assert_refused(&manager, "license_not_found");
        assert!(manager.state().license().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn a_start_without_a_network_shows_the_stored_refusal() {
        for answer in [suspended_answer(), not_found_answer(), trial_ended_answer()] {
            let h = Harness::new();
            h.save_file(license_file()).await;
            h.answer("validate", answer);
            let online = h.started().await;
            h.settle().await;
            assert!(!online.state().grants_access());

            h.go_offline();
            let offline = h.started().await;

            assert_eq!(
                format!("{:?}", offline.state()),
                format!("{:?}", online.state())
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_valid_answer_removes_the_stored_refusal() {
        let h = Harness::new();
        h.save(|_| {}).await;
        h.answer("validate", suspended_answer());
        let manager = h.started().await;
        assert!(h.stored().await.refusal.is_some());

        h.answer("validate", valid_answer());
        manager.refresh().await.unwrap();

        licensed(&manager);
        assert_eq!(h.stored().await.refusal, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_copy_over_the_process_limit_is_never_licensed_and_its_file_stays() {
        let h = Harness::new();
        h.save(|license| {
            license.license_file = Some(license_file());
            license.process_heartbeat_seconds = Some(300);
        })
        .await;
        h.answer("validate", with_processes(valid_answer()));
        h.answer(
            "processes/spawn",
            with_processes(refused(valid_answer(), "process_limit_reached")),
        );
        let manager = h.manager();
        let mut updates = manager.updates();

        manager.start().await;
        h.settle().await;

        assert_refused(&manager, "process_limit_reached");
        assert_eq!(received_types(&mut updates), ["loading", "refused"]);
        let stored = h.stored().await;
        assert_eq!(stored.refusal, None);
        assert_eq!(stored.license_file, Some(license_file()));

        h.go_offline();
        assert_matches!(manager.refresh().await, Err(Error::Network(_)));
        assert_refused(&manager, "process_limit_reached");
    }

    #[tokio::test(start_paused = true)]
    async fn without_an_algorithm_the_start_validates_online() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.save_file(license_file()).await;

        let license = licensed(&h.started().await);

        assert_eq!(license.name.unwrap(), "CIRRUS Team Floating Devices #0007");
        assert_eq!(license.license_file_expires_at, None);
        assert_eq!(h.paths(), ["validate"]);
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_network_and_without_a_file_the_state_is_unverified() {
        let h = Harness::new();
        h.save(|_| {}).await;
        h.go_offline();

        assert_matches!(
            h.started().await.state(),
            LicenseState::Unverified(Error::Network(_))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_expired_file_and_a_clock_that_moved_back_are_unverified() {
        let h = Harness::new();
        h.go_offline();

        h.save_file(license_file()).await;
        h.set_clock(FILE_EXPIRES_AT + SECOND);
        assert_matches!(
            h.started().await.state(),
            LicenseState::Unverified(Error::LicenseFileExpired { .. })
        );

        h.save(|license| {
            license.license_file = Some(license_file());
            license.latest_seen_at = test_now() + 7 * DAY;
        })
        .await;
        h.set_clock(test_now());
        assert_matches!(
            h.started().await.state(),
            LicenseState::Unverified(Error::ClockMovedBack { .. })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_start_with_an_expired_file_stores_a_new_file() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        h.set_clock(FILE_EXPIRES_AT + SECOND);
        let new_file = TestFile {
            issued_at: FILE_EXPIRES_AT,
            expires_at: datetime!(2027-03-16 08:00 UTC),
            ..TestFile::default()
        }
        .build();
        h.answer("check-out", check_out_answer(&new_file));

        let license = licensed(&h.started().await);

        assert_eq!(h.paths(), ["validate", "check-out"]);
        assert_eq!(
            license.license_file_expires_at,
            Some(datetime!(2027-03-16 08:00 UTC))
        );
        assert_eq!(h.stored().await.license_file, Some(new_file));
    }

    #[tokio::test(start_paused = true)]
    async fn a_file_that_shows_an_expired_license_is_refused_without_a_network() {
        let h = Harness::new();
        let file = TestFile {
            license_expires_at: datetime!(2027-01-01 00:00 UTC),
            ..TestFile::default()
        };
        h.save_file(file.build()).await;
        h.go_offline();

        assert_refused(&h.started().await, "expired");
    }

    #[tokio::test(start_paused = true)]
    async fn a_damaged_stored_file_is_removed() {
        let refused = check_out_refused_answer("offline_validation_not_enabled");
        for answers in [
            vec![("validate", valid_answer()), ("check-out", refused)],
            vec![("validate", valid_answer())],
        ] {
            let h = Harness::new();
            h.save_file(damaged_file()).await;
            h.answer_only(answers);

            let license = licensed(&h.started().await);

            assert_eq!(license.license_file_expires_at, None);
            assert_eq!(h.stored().await.license_file, None);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_damaged_stored_file_is_removed_before_the_validation_is_answered() {
        let h = Harness::new();
        h.save_file(damaged_file()).await;
        h.go_offline();
        h.delay("validate", SECOND);
        let manager = h.manager();

        let (_, stored) = tokio::join!(manager.start(), async {
            tokio::time::sleep(SECOND / 2).await;
            h.stored().await
        });

        assert_eq!(stored.license_file, None);
        assert_matches!(manager.state(), LicenseState::Unverified(Error::Network(_)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_file_stays_when_the_device_cannot_be_read() {
        let h = Harness::new();
        let file = TestFile {
            fingerprint: Some(FINGERPRINT),
            ..TestFile::default()
        }
        .build();
        h.save_file(file.clone()).await;
        let manager = h
            .builder()
            .device(|| Err(Error::fingerprint_unavailable("no serial number")))
            .build()
            .unwrap();

        manager.start().await;

        assert_matches!(
            manager.state(),
            LicenseState::Unverified(Error::FingerprintUnavailable(_))
        );
        assert_eq!(h.stored().await.license_file, Some(file));
    }

    #[tokio::test(start_paused = true)]
    async fn a_store_that_cannot_be_read_is_its_own_state() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        h.store.fail("load");
        let manager = h.started().await;

        assert_matches!(
            manager.state(),
            LicenseState::StorageUnavailable(Error::StorageUnavailable(cause))
                if cause.to_string() == "the test store fails"
        );

        h.store.repair();
        manager.start().await;
        licensed(&manager);
    }

    #[tokio::test(start_paused = true)]
    async fn a_valid_file_grants_no_access_without_a_network_under_a_lease() {
        for (heartbeat, processes) in [
            (Some(3600), None),
            (None, Some(300)),
            (Some(3600), Some(300)),
        ] {
            let h = Harness::new();
            h.save(|license| {
                license.license_file = Some(license_file());
                license.heartbeat_seconds = heartbeat;
                license.process_heartbeat_seconds = processes;
            })
            .await;
            h.go_offline();
            let manager = h.manager();
            let mut updates = manager.updates();

            manager.start().await;
            h.settle().await;
            manager.refresh().await.unwrap_err();

            assert_matches!(manager.state(), LicenseState::Unverified(Error::Network(_)));
            assert!(!received_types(&mut updates).contains(&"licensed"));
        }
    }
}

mod activate {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn an_activation_stores_the_key_the_user_and_the_file() {
        let h = Harness::new();
        let manager = h.manager();

        manager
            .activate(ActivateRequest::new("  atlas-7ab34-bamj7-sb9h4-qxjtt\n").user(test_user()))
            .await
            .unwrap();

        let license = licensed(&manager);
        assert_eq!(license.license_key, LICENSE_KEY);
        assert_eq!(license.user, Some(test_user()));
        assert_eq!(license.verified_at, test_now());
        assert_eq!(license.license_file_expires_at, Some(FILE_EXPIRES_AT));
        assert_eq!(h.paths(), ["claim", "check-out"]);
        assert_eq!(h.body(0)["key"], LICENSE_KEY);
        assert_eq!(h.body(0)["user"]["external_ref"], "user-42");
        assert_eq!(h.body(1)["key"], LICENSE_KEY);

        let mut expected =
            StoredLicense::new(LICENSE_KEY.to_owned(), Some(test_user()), test_now());
        expected.license_file = Some(license_file());
        assert_eq!(h.stored().await, expected);
    }

    #[tokio::test(start_paused = true)]
    async fn an_activation_opens_an_encrypted_file_for_this_device() {
        let mut h = Harness::new();
        h.algorithm = Some(LicenseFileAlgorithm::Encrypted);
        let file = TestFile {
            algorithm: LicenseFileAlgorithm::Encrypted,
            fingerprint: Some(FINGERPRINT),
            ..TestFile::default()
        }
        .build();
        h.answer("check-out", check_out_answer(&file));
        let manager = h.manager();

        manager.activate(activation()).await.unwrap();

        assert_eq!(
            licensed(&manager).license_file_expires_at,
            Some(FILE_EXPIRES_AT)
        );
        assert_eq!(h.stored().await.license_file, Some(file));
    }

    async fn assert_failed_activation(h: Harness, is_expected: fn(&Error) -> bool) {
        let manager = h.started().await;

        let error = manager.activate(activation()).await.unwrap_err();

        assert!(is_expected(&error), "{error:?}");
        assert_matches!(manager.state(), LicenseState::Unlicensed);
        assert!(h.store.is_empty());
        assert!(manager.last_error().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_activation_keeps_the_state() {
        let is_suspended = |error: &Error| {
            matches!(
                error,
                Error::LicenseRefused {
                    reason: LicenseReason::Suspended
                }
            )
        };

        let h = Harness::new();
        h.answer("claim", suspended_answer());
        assert_failed_activation(h, is_suspended).await;

        let h = Harness::new();
        h.answer("check-out", check_out_refused_answer("suspended"));
        assert_failed_activation(h, is_suspended).await;

        let mut h = Harness::new();
        h.algorithm = Some(LicenseFileAlgorithm::Encrypted);
        assert_failed_activation(h, |error| matches!(error, Error::InvalidLicenseFile)).await;

        let h = Harness::new();
        h.go_offline();
        assert_failed_activation(h, |error| matches!(error, Error::Network(_))).await;

        let h = Harness::new();
        h.store.fail("save");
        assert_failed_activation(h, |error| matches!(error, Error::StorageUnavailable(_))).await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_activation_without_a_file_is_licensed() {
        let refused = check_out_refused_answer("offline_validation_not_enabled");
        for answers in [
            vec![("claim", valid_answer()), ("check-out", refused)],
            vec![("claim", valid_answer())],
        ] {
            let h = Harness::new();
            h.answer_only(answers);
            let manager = h.manager();

            manager.activate(activation()).await.unwrap();

            assert_eq!(licensed(&manager).license_file_expires_at, None);
            assert_eq!(h.stored().await.license_file, None);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_manager_without_an_algorithm_checks_out_no_file() {
        let mut h = Harness::new();
        h.algorithm = None;
        let manager = h.manager();

        manager.activate(activation()).await.unwrap();

        licensed(&manager);
        assert_eq!(h.paths(), ["claim"]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_answer_corrects_a_clock_that_is_behind_and_the_lease_still_runs() {
        let h = Harness::new();
        h.set_clock(test_now() - 3 * HOUR);
        let answer = with_processes(with_heartbeats(valid_answer()));
        h.answer("claim", answer.clone());
        h.answer("processes/spawn", answer);
        let manager = h.manager();

        manager.activate(activation()).await.unwrap();

        licensed(&manager);
        let stored = h.stored().await;
        assert_eq!(stored.heartbeat_seconds, Some(3600));
        assert_eq!(stored.process_heartbeat_seconds, Some(300));
    }

    #[tokio::test(start_paused = true)]
    async fn an_activation_over_the_process_limit_is_refused_without_an_error() {
        let h = Harness::new();
        h.answer("claim", with_processes(valid_answer()));
        h.answer(
            "processes/spawn",
            with_processes(refused(valid_answer(), "process_limit_reached")),
        );
        let manager = h.manager();

        manager.activate(activation()).await.unwrap();

        assert_refused(&manager, "process_limit_reached");
        assert_eq!(h.stored().await.license_file, Some(license_file()));
    }

    #[tokio::test(start_paused = true)]
    async fn an_activation_of_another_key_changes_the_stored_license() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.save(|_| {}).await;
        let manager = h.started().await;

        manager
            .activate(ActivateRequest::new(" other-key ").user(LicenseUser::new("user-7")))
            .await
            .unwrap();

        assert_eq!(manager.stored_license_key().unwrap(), "OTHER-KEY");
        assert_eq!(manager.stored_user(), Some(LicenseUser::new("user-7")));
        assert_eq!(h.stored().await.license_key, "OTHER-KEY");
    }

    #[tokio::test(start_paused = true)]
    async fn a_released_device_is_activated_again_with_the_stored_license() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.save(|_| {}).await;
        h.answer("validate", refused(valid_answer(), "not_claimed"));
        let manager = h.started().await;
        assert_refused(&manager, "not_claimed");

        let mut request = ActivateRequest::new(manager.stored_license_key().unwrap());
        request.user = manager.stored_user();
        manager.activate(request).await.unwrap();

        licensed(&manager);
        assert_eq!(h.paths(), ["validate", "claim"]);
        assert_eq!(h.stored().await.user, Some(test_user()));
    }
}

mod refresh {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn every_refusal_removes_the_file_and_keeps_the_key() {
        let mut without_limits = suspended_answer();
        without_limits["limits"] = Value::Null;
        for (reason, answer) in [
            ("suspended", suspended_answer()),
            ("license_not_found", not_found_answer()),
            ("not_claimed", refused(valid_answer(), "not_claimed")),
            (
                "device_required",
                refused(valid_answer(), "device_required"),
            ),
            ("new_reason", refused(valid_answer(), "new_reason")),
            ("suspended", without_limits),
        ] {
            let h = Harness::new();
            h.save_file(license_file()).await;
            let manager = h.started().await;
            h.settle().await;
            h.answer("validate", answer);

            manager.refresh().await.unwrap();

            assert_refused(&manager, reason);
            let stored = h.stored().await;
            assert_eq!(stored.license_key, LICENSE_KEY);
            assert_eq!(stored.license_file, None);

            h.go_offline();
            manager.start().await;
            assert_refused(&manager, reason);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_network_the_license_of_the_file_stays() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        let manager = h.started().await;
        h.settle().await;
        h.go_offline();

        assert_matches!(manager.refresh().await, Err(Error::Network(_)));

        assert_eq!(licensed(&manager).verified_at, test_now());
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_network_and_without_a_file_the_state_is_unverified() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.save(|_| {}).await;
        let manager = h.started().await;
        licensed(&manager);
        h.go_offline();

        assert_matches!(manager.refresh().await, Err(Error::Network(_)));

        assert_matches!(manager.state(), LicenseState::Unverified(Error::Network(_)));
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_without_a_valid_signature_is_handled_like_a_network_error() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        h.answer("validate", suspended_answer());
        h.remove_signatures();
        let manager = h.started().await;

        assert_matches!(manager.refresh().await, Err(Error::InvalidSignature));

        licensed(&manager);
        assert_eq!(h.stored().await.license_file, Some(license_file()));
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_check_out_keeps_the_old_file_and_a_refused_one_removes_it() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        h.cut_off("check-out");
        let manager = h.started().await;

        manager.refresh().await.unwrap();
        assert_eq!(
            licensed(&manager).license_file_expires_at,
            Some(FILE_EXPIRES_AT)
        );
        assert_eq!(h.stored().await.license_file, Some(license_file()));

        h.answer("check-out", check_out_refused_answer("suspended"));
        manager.refresh().await.unwrap();
        assert_refused(&manager, "suspended");
        assert_eq!(h.stored().await.license_file, None);
    }

    #[tokio::test(start_paused = true)]
    async fn the_calls_send_no_request_without_a_stored_license() {
        let h = Harness::new();
        let manager = h.manager();

        manager.refresh().await.unwrap();
        manager.release().await.unwrap();
        manager.stop().await;

        assert!(h.paths().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_refresh_that_cannot_be_stored_is_its_own_state() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        let manager = h.started().await;
        h.settle().await;
        h.store.fail("save");

        assert_matches!(manager.refresh().await, Err(Error::StorageUnavailable(_)));

        assert_matches!(manager.state(), LicenseState::StorageUnavailable(_));
        assert_eq!(manager.stored_license_key(), None);
        assert_eq!(manager.stored_user(), None);
    }
}

mod leases {
    use super::*;

    async fn save_with_leases(h: &Harness) {
        h.save(|license| {
            license.license_file = Some(license_file());
            license.heartbeat_seconds = Some(3600);
            license.process_heartbeat_seconds = Some(300);
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_start_from_the_file_sends_a_heartbeat_and_spawns_before_it_returns() {
        let h = Harness::new();
        save_with_leases(&h).await;
        let answer = with_processes(with_heartbeats(valid_answer()));
        h.answer_only([("heartbeat", answer.clone()), ("processes/spawn", answer)]);
        h.delay("validate", SECOND);

        licensed(&h.started().await);

        assert_eq!(h.paths()[..2], ["heartbeat", "processes/spawn"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_license_file_with_heartbeats_needs_a_confirmed_lease() {
        for is_online in [true, false] {
            let h = Harness::new();
            h.save_file(TestFile::heartbeats().build()).await;
            h.go_offline();
            if is_online {
                h.answer("heartbeat", with_heartbeats(valid_answer()));
            }

            let manager = h.started().await;
            h.settle().await;

            assert_eq!(manager.state().grants_access(), is_online);
            assert_eq!(h.stored().await.heartbeat_seconds, Some(3600));
            manager.stop().await;
            assert_eq!(h.paths().first().unwrap(), "heartbeat");
            assert_eq!(h.paths().last().unwrap(), "release");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_license_file_with_processes_needs_a_confirmed_lease() {
        for is_online in [true, false] {
            let h = Harness::new();
            h.save(|license| {
                license.license_file = Some(TestFile::processes(true).build());
                license.process_heartbeat_seconds = Some(24 * 3600);
            })
            .await;
            h.go_offline();
            if is_online {
                h.answer("processes/spawn", with_processes(valid_answer()));
            }

            let manager = h.started().await;
            h.settle().await;

            assert_eq!(manager.state().grants_access(), is_online);
            assert_eq!(h.stored().await.process_heartbeat_seconds, Some(300));
            assert_eq!(h.paths()[0], "processes/spawn");
        }
    }

    // A license keeps its own process limit after its policy stops tracking processes. A spawn is then refused, so the
    // limit must not make the manager wait for a lease.
    #[tokio::test(start_paused = true)]
    async fn a_license_file_with_only_a_process_limit_grants_access_without_a_network() {
        let h = Harness::new();
        h.save_file(TestFile::processes(false).build()).await;
        h.go_offline();

        let manager = h.started().await;
        h.settle().await;

        assert_eq!(licensed(&manager).limits.max_processes, Some(1));
        assert_eq!(h.paths(), ["validate"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_start_without_a_network_follows_a_policy_that_changed() {
        let not_required = refused(valid_answer(), "heartbeat_not_required");
        let not_tracked = refused(valid_answer(), "process_tracking_not_enabled");
        let heartbeats = || TestFile::heartbeats().build();
        let processes = |is_tracked| TestFile::processes(is_tracked).build();
        for (old_file, answer, lease_answer, new_file, grants_access) in [
            (
                license_file(),
                with_heartbeats(valid_answer()),
                None,
                heartbeats(),
                false,
            ),
            (
                heartbeats(),
                valid_answer(),
                Some(not_required),
                license_file(),
                true,
            ),
            (
                processes(false),
                with_processes(valid_answer()),
                None,
                processes(true),
                false,
            ),
            (
                license_file(),
                with_processes(valid_answer()),
                None,
                processes(true),
                false,
            ),
            (
                processes(true),
                valid_answer(),
                Some(not_tracked),
                processes(false),
                true,
            ),
        ] {
            let h = Harness::new();
            h.save_file(old_file).await;
            h.answer("validate", answer.clone());
            h.answer("check-out", check_out_answer(&new_file));
            let lease_answer = lease_answer.unwrap_or(answer);
            h.answer("heartbeat", lease_answer.clone());
            h.answer("processes/spawn", lease_answer);
            let manager = h.started().await;
            h.settle().await;
            licensed(&manager);
            assert_eq!(h.stored().await.license_file, Some(new_file));
            manager.stop().await;

            h.go_offline();
            assert_eq!(h.started().await.state().grants_access(), grants_access);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_lease_that_ended_is_claimed_again_and_the_process_is_spawned_again() {
        let h = Harness::new();
        save_with_leases(&h).await;
        let answer = with_processes(with_heartbeats(valid_answer()));
        h.answer_only([
            ("heartbeat", not_claimed_under_heartbeats()),
            ("claim", answer.clone()),
            ("processes/spawn", answer),
        ]);

        licensed(&h.started().await);

        assert_eq!(h.paths()[..3], ["heartbeat", "claim", "processes/spawn"]);
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_failed_claim_no_spawn_is_sent_and_the_file_stays() {
        let h = Harness::new();
        save_with_leases(&h).await;
        h.answer_only([("heartbeat", with_processes(not_claimed_under_heartbeats()))]);

        let manager = h.started().await;

        assert_matches!(manager.state(), LicenseState::Unverified(Error::Network(_)));
        assert_eq!(h.paths()[..2], ["heartbeat", "claim"]);
        assert!(!h.paths().iter().any(|path| path == "processes/spawn"));
        let stored = h.stored().await;
        assert_eq!(stored.license_file, Some(license_file()));
        assert_eq!(stored.refusal, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_spawn_claims_a_lost_lease_only_once() {
        let mut h = Harness::new();
        h.algorithm = None;
        let answer = with_processes(with_heartbeats(valid_answer()));
        h.answer("claim", answer);
        h.answer(
            "processes/spawn",
            with_processes(not_claimed_under_heartbeats()),
        );
        let manager = h.manager();

        manager.activate(activation()).await.unwrap();

        assert_refused(&manager, "not_claimed");
        assert_eq!(
            h.paths(),
            ["claim", "processes/spawn", "claim", "processes/spawn"]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_process_that_is_not_known_is_spawned_again() {
        let mut h = Harness::new();
        h.algorithm = None;
        for path in ["claim", "validate", "processes/spawn"] {
            h.answer(path, with_processes(valid_answer()));
        }
        h.answer(
            "processes/heartbeat",
            with_processes(refused(valid_answer(), "process_not_spawned")),
        );
        let manager = h.manager();
        manager.activate(activation()).await.unwrap();

        manager.refresh().await.unwrap();
        assert_eq!(h.paths(), ["claim", "processes/spawn", "validate"]);

        tokio::time::sleep(280 * SECOND).await;
        assert_eq!(h.paths()[3..], ["processes/heartbeat", "processes/spawn"]);
        licensed(&manager);
    }

    #[tokio::test(start_paused = true)]
    async fn a_network_failure_keeps_the_access_only_until_the_lease_ends() {
        let h = Harness::new();
        h.answer("claim", with_heartbeats(valid_answer()));
        let manager = h.manager();
        manager.activate(activation()).await.unwrap();
        h.go_offline();

        tokio::time::sleep(89 * MINUTE).await;
        manager.refresh().await.unwrap_err();
        licensed(&manager);

        tokio::time::sleep(MINUTE).await;
        manager.refresh().await.unwrap_err();
        assert_matches!(manager.state(), LicenseState::Unverified(Error::Network(_)));
    }

    #[tokio::test(start_paused = true)]
    async fn the_lease_of_a_slow_claim_is_measured_from_the_time_of_sending() {
        let h = Harness::new();
        h.answer("claim", with_heartbeats(valid_answer()));
        h.delay("claim", 10 * SECOND);
        let manager = h.manager();
        manager.activate(activation()).await.unwrap();
        h.go_offline();

        tokio::time::sleep(90 * MINUTE - 11 * SECOND).await;
        manager.refresh().await.unwrap_err();
        licensed(&manager);

        tokio::time::sleep(SECOND).await;
        manager.refresh().await.unwrap_err();
        assert_matches!(manager.state(), LicenseState::Unverified(Error::Network(_)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_of_the_clock_does_not_move_the_end_of_a_lease() {
        for clock in [test_now() + DAY, test_now() - 4 * MINUTE] {
            let h = Harness::new();
            h.answer("claim", with_heartbeats(valid_answer()));
            let manager = h.manager();
            manager.activate(activation()).await.unwrap();
            h.go_offline();

            h.set_clock(clock);
            manager.refresh().await.unwrap_err();
            licensed(&manager);
            tokio::time::sleep(89 * MINUTE).await;
            manager.refresh().await.unwrap_err();
            licensed(&manager);

            tokio::time::sleep(MINUTE).await;
            manager.refresh().await.unwrap_err();
            assert_matches!(manager.state(), LicenseState::Unverified(Error::Network(_)));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_validation_after_an_ended_lease_claims_again_only_under_heartbeats() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.save(|_| {}).await;
        h.answer("validate", not_claimed_under_heartbeats());
        h.answer("claim", with_heartbeats(valid_answer()));

        licensed(&h.started().await);
        assert_eq!(h.paths(), ["validate", "claim"]);

        h.answer("validate", refused(valid_answer(), "not_claimed"));
        assert_refused(&h.started().await, "not_claimed");
        assert_eq!(h.paths(), ["validate", "claim", "validate"]);
    }
}

mod time_of_the_manager {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn the_signed_date_sets_the_latest_seen_time() {
        for latest_seen_at in [test_now() + HOUR, test_now() - HOUR] {
            let h = Harness::new();
            h.save(|license| license.latest_seen_at = latest_seen_at)
                .await;

            h.started().await;

            assert_eq!(h.stored().await.latest_seen_at, test_now());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_clock_that_is_set_to_the_latest_seen_time_still_uses_up_the_file() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        h.go_offline();

        for _ in 0..3 {
            h.set_clock(h.stored().await.latest_seen_at);
            let manager = h.started().await;
            licensed(&manager);
            tokio::time::sleep(11 * DAY).await;
            manager.stop().await;
        }

        h.set_clock(h.stored().await.latest_seen_at);
        assert_matches!(
            h.started().await.state(),
            LicenseState::Unverified(Error::LicenseFileExpired { .. })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_start_with_the_clock_of_an_earlier_start_is_unverified() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        h.go_offline();
        let first = h.started().await;
        tokio::time::sleep(2 * HOUR).await;
        first.stop().await;

        h.set_clock(test_now());

        assert_matches!(
            h.started().await.state(),
            LicenseState::Unverified(Error::ClockMovedBack { .. })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_clock_that_is_set_back_during_a_run_does_not_move_the_time_back() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        h.go_offline();
        let manager = h.started().await;

        tokio::time::sleep(10 * MINUTE).await;
        h.set_clock(test_now() - DAY);
        manager.stop().await;

        assert_eq!(h.stored().await.latest_seen_at, test_now() + 10 * MINUTE);
    }
}

mod updates {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn the_updates_start_with_the_current_state_and_give_each_new_state() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.save(|_| {}).await;
        let manager = h.manager();
        let mut updates = manager.updates();

        manager.start().await;
        manager.refresh().await.unwrap();
        manager.release().await.unwrap();

        assert_eq!(
            received_types(&mut updates),
            ["loading", "licensed", "unlicensed"]
        );
        let mut later = manager.updates();
        assert_matches!(later.next().await, Some(LicenseState::Unlicensed));

        drop(manager);
        assert!(updates.next().await.is_none());
        assert!(later.next().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn updates_that_are_dropped_do_not_stop_the_other_updates() {
        let h = Harness::new();
        let manager = h.manager();
        let mut updates = manager.updates();
        drop(manager.updates());

        manager.start().await;

        assert_eq!(received_types(&mut updates), ["loading", "unlicensed"]);
    }
}

mod release_and_forget {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_release_removes_the_stored_license_when_the_device_holds_no_slot() {
        for answer in [
            json!({ "released": true, "reason": null }),
            json!({ "released": false, "reason": "not_claimed" }),
            json!({ "released": false, "reason": "license_not_found" }),
            json!({ "released": false, "reason": "release_not_allowed" }),
        ] {
            let h = Harness::new();
            h.save_file(license_file()).await;
            h.answer("release", answer);
            let manager = h.started().await;

            manager.release().await.unwrap();

            assert_matches!(manager.state(), LicenseState::Unlicensed);
            assert!(h.store.is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_release_keeps_the_license() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        let manager = h.started().await;

        h.answer(
            "release",
            json!({ "released": false, "reason": "product_mismatch" }),
        );
        assert_matches!(
            manager.release().await,
            Err(Error::LicenseRefused {
                reason: LicenseReason::ProductMismatch
            })
        );
        h.cut_off("release");
        assert_matches!(manager.release().await, Err(Error::Network(_)));

        licensed(&manager);
        assert_eq!(h.stored().await.license_key, LICENSE_KEY);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_release_sets_the_latest_seen_time() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.save(|license| license.latest_seen_at = test_now() + DAY)
            .await;
        h.answer_only([(
            "release",
            json!({ "released": false, "reason": "product_mismatch" }),
        )]);
        let manager = h.started().await;

        manager.release().await.unwrap_err();

        assert_eq!(h.stored().await.latest_seen_at, test_now());
    }

    #[tokio::test(start_paused = true)]
    async fn the_release_of_a_trial_sends_no_request() {
        let h = Harness::new();
        h.save(|license| {
            license.trial = true;
            license.license_file = Some(trial_file());
        })
        .await;
        h.go_offline();
        let manager = h.started().await;
        trial(&manager);

        manager.release().await.unwrap();

        assert_matches!(manager.state(), LicenseState::Unlicensed);
        assert!(h.store.is_empty());
        assert!(!h.paths().iter().any(|path| path == "release"));
    }

    #[tokio::test(start_paused = true)]
    async fn forget_removes_the_license_without_a_request() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        let manager = h.started().await;
        h.settle().await;

        manager.forget().await.unwrap();

        assert_matches!(manager.state(), LicenseState::Unlicensed);
        assert!(h.store.is_empty());
        assert_eq!(h.paths(), ["validate", "check-out"]);
    }

    #[tokio::test(start_paused = true)]
    async fn forget_removes_a_stored_license_that_cannot_be_read() {
        let h = Harness::new();
        h.store.set_value(r#"{"version":2,"license_key":"KEY"}"#);
        let manager = h.started().await;
        assert_matches!(manager.state(), LicenseState::StorageUnavailable(_));

        manager.forget().await.unwrap();

        assert_matches!(manager.state(), LicenseState::Unlicensed);
        manager
            .import_license(ImportLicenseRequest::new(LICENSE_KEY, license_file()))
            .await
            .unwrap();
        licensed(&manager);
    }

    #[tokio::test(start_paused = true)]
    async fn forget_that_cannot_delete_is_storage_unavailable() {
        let h = Harness::new();
        h.save(|_| {}).await;
        h.store.fail("delete");
        let manager = h.manager();

        assert_matches!(manager.forget().await, Err(Error::StorageUnavailable(_)));

        assert_matches!(manager.state(), LicenseState::StorageUnavailable(_));
        assert_eq!(h.stored().await.license_key, LICENSE_KEY);
    }

    #[tokio::test(start_paused = true)]
    async fn the_stored_license_is_known_after_the_start_and_until_forget() {
        for (expected, answers) in [
            ("licensed", vec![("validate", valid_answer())]),
            ("unverified", vec![]),
            ("trial_ended", vec![("validate", trial_ended_answer())]),
            (
                "refused",
                vec![("validate", refused(valid_answer(), "not_claimed"))],
            ),
        ] {
            let h = Harness::new();
            h.save(|_| {}).await;
            h.answer_only(answers);
            let manager = h.manager();
            assert_eq!(manager.stored_license_key(), None);

            manager.start().await;
            assert_eq!(type_of(&manager.state()), expected);
            assert_eq!(manager.stored_license_key().unwrap(), LICENSE_KEY);
            assert_eq!(manager.stored_user(), Some(test_user()));

            manager.forget().await.unwrap();
            assert_eq!(manager.stored_license_key(), None);
            assert_eq!(manager.stored_user(), None);
        }
    }
}

mod update_headers {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn they_have_the_stored_key_and_the_fingerprint() {
        let h = Harness::new();
        h.save(|_| {}).await;
        let manager = h.manager();
        assert!(manager.update_headers().is_empty());

        manager.start().await;
        let headers = manager.update_headers();
        assert_eq!(headers.len(), 2);
        assert_eq!(headers["seatify-license-key"], LICENSE_KEY);
        assert_eq!(headers["seatify-device-fingerprint"], FINGERPRINT);

        manager.forget().await.unwrap();
        assert!(manager.update_headers().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_device_without_a_fingerprint_does_not_stop_an_update() {
        let h = Harness::new();
        h.save(|_| {}).await;
        let manager = h
            .builder()
            .device(|| Err(Error::fingerprint_unavailable("the test has no device")))
            .build()
            .unwrap();

        manager.start().await;

        let headers = manager.update_headers();
        assert_eq!(headers.len(), 1);
        assert_eq!(headers["seatify-license-key"], LICENSE_KEY);
    }
}

mod start_trial {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_trial_start_stores_the_key_the_user_and_the_file() {
        let h = Harness::new();
        h.answer("start-trial", with_key(trial_answer()));
        h.answer("check-out", check_out_answer(&trial_file()));
        let manager = h.manager();

        manager
            .start_trial(ManagedTrialRequest::new().user(test_user()))
            .await
            .unwrap();

        let license = trial(&manager);
        assert_eq!(license.license_key, LICENSE_KEY);
        assert_eq!(license.expires_at, Some(TRIAL_EXPIRES_AT));
        assert_eq!(license.license_file_expires_at, Some(FILE_EXPIRES_AT));
        assert_eq!(h.paths(), ["start-trial", "check-out"]);
        assert_eq!(h.body(0)["user"]["external_ref"], "user-42");
        let stored = h.stored().await;
        assert_eq!(stored.user, Some(test_user()));
        assert_eq!(stored.license_file, Some(trial_file()));
        assert!(stored.trial);
    }

    #[tokio::test(start_paused = true)]
    async fn a_second_trial_start_keeps_the_stored_user() {
        let h = Harness::new();
        h.save(|license| license.trial = true).await;
        h.answer("start-trial", with_key(trial_answer()));
        let manager = h.manager();

        manager
            .start_trial(ManagedTrialRequest::new())
            .await
            .unwrap();

        assert_eq!(trial(&manager).user, Some(test_user()));
        assert_eq!(h.stored().await.user, Some(test_user()));
    }

    #[tokio::test(start_paused = true)]
    async fn an_ended_trial_stores_the_key_without_a_file() {
        let h = Harness::new();
        h.answer("start-trial", with_key(trial_ended_answer()));
        let manager = h.manager();

        manager
            .start_trial(ManagedTrialRequest::new())
            .await
            .unwrap();

        let license = trial_ended(&manager);
        assert_eq!(license.status, LicenseStatus::Expired);
        assert!(license.expired);
        assert_eq!(license.expires_at, Some(datetime!(2027-01-01 00:00 UTC)));
        assert_eq!(license.license_file_expires_at, None);
        assert_eq!(h.paths(), ["start-trial"]);
        let stored = h.stored().await;
        assert_eq!(stored.license_key, LICENSE_KEY);
        assert_eq!(stored.license_file, None);
        assert!(stored.trial);
    }

    #[tokio::test(start_paused = true)]
    async fn a_suspended_trial_stores_the_key_and_is_refused() {
        let h = Harness::new();
        let answer = with_trial(suspended_answer(), "2027-01-29T08:00:00Z");
        h.answer("start-trial", with_key(answer));
        let manager = h.manager();

        manager
            .start_trial(ManagedTrialRequest::new())
            .await
            .unwrap();

        assert_refused(&manager, "suspended");
        assert_eq!(h.stored().await.license_key, LICENSE_KEY);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_trial_start_stores_no_license() {
        for expected in ["trial_not_enabled", "trial_limit_reached"] {
            let h = Harness::new();
            let mut answer = not_found_answer();
            answer["reason"] = json!(expected);
            h.answer("start-trial", answer);
            let manager = h.started().await;

            assert_matches!(
                manager.start_trial(ManagedTrialRequest::new()).await,
                Err(Error::LicenseRefused { reason }) if reason.as_str() == expected
            );

            assert_matches!(manager.state(), LicenseState::Unlicensed);
            assert!(h.store.is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_trial_start_fails_when_the_stored_license_is_not_a_trial() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        let manager = h.manager();

        assert_matches!(
            manager.start_trial(ManagedTrialRequest::new()).await,
            Err(Error::LicenseAlreadyStored)
        );

        assert!(h.paths().is_empty());
        assert_matches!(manager.state(), LicenseState::Loading);
        assert_eq!(h.stored().await.license_file, Some(license_file()));
    }

    #[tokio::test(start_paused = true)]
    async fn a_trial_file_shows_the_trial_and_its_end_without_a_network() {
        let h = Harness::new();
        h.save_file(trial_file()).await;
        h.go_offline();

        let manager = h.started().await;
        assert_eq!(trial(&manager).expires_at, Some(TRIAL_EXPIRES_AT));
        assert!(h.stored().await.trial);

        h.set_clock(TRIAL_EXPIRES_AT + SECOND);
        let license = trial_ended(&h.started().await);
        assert_eq!(license.status, LicenseStatus::Expired);
    }

    #[tokio::test(start_paused = true)]
    async fn a_validation_and_a_check_out_that_answer_expired_end_the_trial() {
        for (path, answer) in [
            ("validate", trial_ended_answer()),
            ("check-out", check_out_refused_answer("expired")),
        ] {
            let h = Harness::new();
            h.save_file(trial_file()).await;
            h.answer("validate", trial_answer());
            h.answer("check-out", check_out_answer(&trial_file()));
            let manager = h.started().await;
            h.settle().await;
            trial(&manager);
            h.answer(path, answer);

            manager.refresh().await.unwrap();

            let license = trial_ended(&manager);
            assert_eq!(license.status, LicenseStatus::Expired);
            assert!(license.expired);
            assert_eq!(license.license_file_expires_at, None);
            let stored = h.stored().await;
            assert_eq!(stored.license_key, LICENSE_KEY);
            assert_eq!(stored.license_file, None);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_activation_decides_whether_the_license_is_a_trial() {
        let h = Harness::new();
        h.save(|license| license.trial = true).await;
        let manager = h.manager();

        manager.activate(activation()).await.unwrap();
        licensed(&manager);
        assert!(!h.stored().await.trial);

        h.answer("claim", trial_answer());
        manager.activate(activation()).await.unwrap();
        trial(&manager);
        assert!(h.stored().await.trial);
    }
}

mod import_license {
    use super::*;

    fn import() -> ImportLicenseRequest {
        ImportLicenseRequest::new(LICENSE_KEY, license_file())
    }

    #[tokio::test(start_paused = true)]
    async fn an_import_with_a_valid_file_is_licensed_and_validates_in_the_background() {
        let h = Harness::new();
        h.delay("validate", SECOND);
        let manager = h.manager();

        manager
            .import_license(
                ImportLicenseRequest::new("  atlas-7ab34-bamj7-sb9h4-qxjtt\n", license_file())
                    .user(test_user()),
            )
            .await
            .unwrap();

        let license = licensed(&manager);
        assert_eq!(license.license_key, LICENSE_KEY);
        assert_eq!(license.verified_at, test_now());
        assert_eq!(license.license_file_expires_at, Some(FILE_EXPIRES_AT));
        let stored = h.stored().await;
        assert_eq!(stored.user, Some(test_user()));
        assert_eq!(stored.license_file, Some(license_file()));
        assert_eq!(stored.latest_seen_at, test_now());
        tokio::time::sleep(2 * SECOND).await;
        assert_eq!(h.paths(), ["validate", "check-out"]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_import_without_a_network_is_licensed() {
        let mut h = Harness::new();
        h.algorithm = Some(LicenseFileAlgorithm::Encrypted);
        h.go_offline();
        h.set_clock(test_now() + DAY);
        let file = TestFile {
            algorithm: LicenseFileAlgorithm::Encrypted,
            fingerprint: Some(FINGERPRINT),
            ..TestFile::default()
        };
        let manager = h.manager();

        manager
            .import_license(ImportLicenseRequest::new(LICENSE_KEY, file.build()))
            .await
            .unwrap();

        licensed(&manager);
        assert_eq!(h.stored().await.latest_seen_at, test_now() + DAY);
    }

    #[tokio::test(start_paused = true)]
    async fn an_import_of_a_trial_file_is_a_trial() {
        let h = Harness::new();
        h.go_offline();
        let manager = h.manager();

        manager
            .import_license(ImportLicenseRequest::new(LICENSE_KEY, trial_file()))
            .await
            .unwrap();

        assert_eq!(trial(&manager).expires_at, Some(TRIAL_EXPIRES_AT));
        assert!(h.stored().await.trial);
    }

    #[tokio::test(start_paused = true)]
    async fn an_import_under_a_lease_needs_a_confirmed_lease() {
        for (path, file, answer) in [
            (
                "heartbeat",
                TestFile::heartbeats(),
                with_heartbeats(valid_answer()),
            ),
            (
                "processes/spawn",
                TestFile::processes(true),
                with_processes(valid_answer()),
            ),
        ] {
            for is_online in [true, false] {
                let h = Harness::new();
                h.go_offline();
                h.delay("validate", SECOND);
                if is_online {
                    h.answer(path, answer.clone());
                }
                let manager = h.manager();

                manager
                    .import_license(ImportLicenseRequest::new(LICENSE_KEY, file.build()))
                    .await
                    .unwrap();

                assert_eq!(manager.state().grants_access(), is_online);
                assert_eq!(h.paths()[0], path);
                let stored = h.stored().await;
                assert_eq!(
                    (stored.heartbeat_seconds, stored.process_heartbeat_seconds),
                    if path == "heartbeat" {
                        (Some(3600), None)
                    } else {
                        (None, Some(300))
                    }
                );
            }
        }
    }

    async fn assert_failed_import(
        h: Harness,
        request: ImportLicenseRequest,
        is_expected: fn(&Error) -> bool,
    ) {
        let manager = h.manager();

        let error = manager.import_license(request).await.unwrap_err();

        assert!(is_expected(&error), "{error:?}");
        assert_matches!(manager.state(), LicenseState::Loading);
        assert!(h.store.is_empty());
        assert!(h.paths().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_import_keeps_the_state() {
        let is_invalid = |error: &Error| matches!(error, Error::InvalidLicenseFile);

        let file = TestFile {
            fingerprint: Some("other-device"),
            ..TestFile::default()
        };
        let request = ImportLicenseRequest::new(LICENSE_KEY, file.build());
        assert_failed_import(Harness::new(), request, is_invalid).await;

        let request = ImportLicenseRequest::new("OTHER-KEY", license_file());
        assert_failed_import(Harness::new(), request, is_invalid).await;

        let mut h = Harness::new();
        h.algorithm = None;
        assert_failed_import(h, import(), is_invalid).await;

        let h = Harness::new();
        h.set_clock(FILE_EXPIRES_AT + SECOND);
        assert_failed_import(h, import(), |error| {
            matches!(error, Error::LicenseFileExpired { .. })
        })
        .await;

        let request = import().latest_seen_at(test_now() + 7 * DAY);
        assert_failed_import(Harness::new(), request, |error| {
            matches!(error, Error::ClockMovedBack { .. })
        })
        .await;

        let file = TestFile {
            license_expires_at: datetime!(2027-01-01 00:00 UTC),
            ..TestFile::default()
        };
        let request = ImportLicenseRequest::new(LICENSE_KEY, file.build());
        assert_failed_import(Harness::new(), request, |error| {
            matches!(
                error,
                Error::LicenseRefused {
                    reason: LicenseReason::Expired
                }
            )
        })
        .await;

        let h = Harness::new();
        h.store.fail("save");
        assert_failed_import(h, import(), |error| {
            matches!(error, Error::StorageUnavailable(_))
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_import_keeps_a_later_latest_seen_time() {
        let h = Harness::new();
        h.go_offline();
        let latest_seen_at = test_now() + 200 * SECOND;

        h.manager()
            .import_license(import().latest_seen_at(latest_seen_at))
            .await
            .unwrap();

        assert_eq!(h.stored().await.latest_seen_at, latest_seen_at);
    }

    #[tokio::test(start_paused = true)]
    async fn an_import_fails_when_a_license_is_stored() {
        let h = Harness::new();
        h.save(|_| {}).await;
        let manager = h.manager();

        assert_matches!(
            manager.import_license(import()).await,
            Err(Error::LicenseAlreadyStored)
        );

        assert_matches!(manager.state(), LicenseState::Loading);
        assert_eq!(h.stored().await.license_file, None);
    }
}

mod last_error {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn it_is_the_error_of_the_latest_validation() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        h.go_offline();
        let manager = h.started().await;
        h.settle().await;
        assert_matches!(manager.last_error(), Some(Error::Network(_)));
        licensed(&manager);

        h.answer("validate", valid_answer());
        h.answer("check-out", check_out_answer(&license_file()));
        manager.refresh().await.unwrap();
        assert!(manager.last_error().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn it_is_the_error_of_the_check_out() {
        let h = Harness::new();
        h.save(|_| {}).await;
        h.cut_off("check-out");
        let manager = h.started().await;
        licensed(&manager);
        assert_matches!(manager.last_error(), Some(Error::Network(_)));

        let file = TestFile {
            license_key: "OTHER-KEY",
            ..TestFile::default()
        };
        h.answer("check-out", check_out_answer(&file.build()));
        manager.refresh().await.unwrap();
        licensed(&manager);
        assert_matches!(manager.last_error(), Some(Error::InvalidLicenseFile));
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_and_a_release_clear_it() {
        for is_release in [true, false] {
            let h = Harness::new();
            h.save(|_| {}).await;
            h.go_offline();
            let manager = h.started().await;
            assert_matches!(manager.last_error(), Some(Error::Network(_)));

            h.answer("validate", suspended_answer());
            h.answer("release", json!({ "released": true, "reason": null }));
            if is_release {
                manager.release().await.unwrap();
            } else {
                manager.refresh().await.unwrap();
            }

            assert!(manager.last_error().is_none());
        }
    }
}

mod order_of_the_calls {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn calls_run_one_at_a_time_in_their_order() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.save(|_| {}).await;
        let manager = h.started().await;
        h.delay("validate", SECOND);

        let (first, second, release, ()) = tokio::join!(
            manager.refresh(),
            manager.refresh(),
            manager.release(),
            async {
                tokio::time::sleep(SECOND / 2).await;
                assert_eq!(h.paths(), ["validate", "validate"]);
            }
        );
        first.unwrap();
        second.unwrap();
        release.unwrap();

        assert_eq!(h.paths(), ["validate", "validate", "validate", "release"]);
        assert_matches!(manager.state(), LicenseState::Unlicensed);
    }

    #[tokio::test(start_paused = true)]
    async fn a_dropped_call_gives_up_its_place_and_the_later_calls_keep_their_order() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.save(|_| {}).await;
        let manager = h.started().await;
        h.delay("validate", 10 * SECOND);

        let (refresh, dropped, release) = tokio::join!(
            manager.refresh(),
            timeout(SECOND, manager.forget()),
            manager.release()
        );

        refresh.unwrap();
        dropped.unwrap_err();
        release.unwrap();
        assert_eq!(h.paths(), ["validate", "validate", "release"]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_manager_finishes_a_dropped_start_as_without_a_network() {
        let h = Harness::new();
        h.save(|_| {}).await;
        h.delay("validate", 10 * SECOND);
        let manager = h.manager();

        timeout(3 * SECOND, manager.start()).await.unwrap_err();
        assert_matches!(manager.state(), LicenseState::Loading);
        h.settle().await;

        assert_matches!(manager.state(), LicenseState::Unverified(Error::Network(_)));
        h.delay("validate", Duration::ZERO);
        manager.refresh().await.unwrap();
        licensed(&manager);
    }

    #[tokio::test(start_paused = true)]
    async fn a_dropped_activation_stores_no_license_before_the_claim_is_answered() {
        let h = Harness::new();
        h.delay("claim", 10 * SECOND);
        let manager = h.started().await;

        timeout(SECOND, manager.activate(activation()))
            .await
            .unwrap_err();
        tokio::time::sleep(MINUTE).await;

        assert_matches!(manager.state(), LicenseState::Unlicensed);
        assert!(h.store.is_empty());
        assert_eq!(h.paths(), ["claim"]);
    }
}

mod stop {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_stop_releases_the_device_under_heartbeats_and_the_next_start_claims_it_again() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.answer("claim", with_heartbeats(valid_answer()));
        let manager = h.manager();
        manager.activate(activation()).await.unwrap();

        manager.stop().await;

        assert_eq!(h.paths(), ["claim", "release"]);
        licensed(&manager);
        assert_eq!(h.stored().await.license_key, LICENSE_KEY);

        h.answer("validate", not_claimed_under_heartbeats());
        manager.start().await;
        licensed(&manager);
        assert_eq!(h.paths(), ["claim", "release", "validate", "claim"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_reports_the_exit_of_the_process() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.answer("claim", with_processes(valid_answer()));
        h.answer("processes/spawn", with_processes(valid_answer()));
        h.answer("processes/exit", json!({ "exited": true, "reason": null }));
        let manager = h.manager();
        manager.activate(activation()).await.unwrap();

        manager.stop().await;

        assert_eq!(h.paths(), ["claim", "processes/spawn", "processes/exit"]);
        assert_eq!(h.body(1)["process"], h.body(2)["process"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_lets_the_validation_in_the_background_finish() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        h.answer("validate", suspended_answer());
        h.delay("validate", SECOND);
        let manager = h.started().await;

        manager.stop().await;

        let stored = h.stored().await;
        assert_eq!(stored.license_file, None);
        assert_eq!(stored.refusal.unwrap().reason, LicenseReason::Suspended);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_ends_a_validation_that_takes_too_long() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        h.delay("validate", MINUTE);
        let manager = h.started().await;
        let started = Instant::now();

        manager.stop().await;

        assert_eq!(started.elapsed(), 2 * SECOND);
        licensed(&manager);
        assert!(manager.last_error().is_none());
        assert_eq!(h.stored().await.latest_seen_at, test_now() + 2 * SECOND);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_does_not_wait_longer_for_its_own_request() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.answer("claim", with_heartbeats(valid_answer()));
        h.delay("release", MINUTE);
        let manager = h.manager();
        manager.activate(activation()).await.unwrap();
        let started = Instant::now();

        manager.stop().await;

        assert_eq!(started.elapsed(), 2 * SECOND);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_that_gives_up_its_wait_still_ends_the_later_validation() {
        let h = Harness::new();
        h.save_file(TestFile::heartbeats().build()).await;
        h.answer("heartbeat", with_heartbeats(valid_answer()));
        h.delay("heartbeat", 5 * SECOND);
        let manager = h.manager();
        let started = Instant::now();

        tokio::join!(manager.start(), async {
            manager.stop().await;
            assert_eq!(started.elapsed(), 3 * SECOND);
            assert_matches!(manager.state(), LicenseState::Loading);
        });
        tokio::time::sleep(HOUR).await;

        licensed(&manager);
        assert_eq!(h.paths(), ["heartbeat"]);
    }
}

mod two_copies {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_copy_does_not_write_back_a_license_that_another_copy_released() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        let running = h.started().await;
        let other = h.started().await;
        h.settle().await;

        other.release().await.unwrap();
        tokio::time::sleep(HOUR).await;
        running.refresh().await.unwrap();
        running.stop().await;

        assert!(h.store.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_copy_does_not_replace_a_license_that_another_copy_activated() {
        let mut h = Harness::new();
        h.algorithm = None;
        h.save(|_| {}).await;
        let running = h.started().await;
        let other = h.started().await;

        other
            .activate(ActivateRequest::new("OTHER-KEY"))
            .await
            .unwrap();
        tokio::time::sleep(HOUR).await;
        running.refresh().await.unwrap();
        running.stop().await;

        assert_eq!(h.stored().await.license_key, "OTHER-KEY");
    }

    #[tokio::test(start_paused = true)]
    async fn a_copy_without_a_network_keeps_a_refusal_that_another_copy_stored() {
        let h = Harness::new();
        h.save_file(license_file()).await;
        let running = h.started().await;
        let other = h.started().await;
        h.settle().await;
        h.answer("validate", suspended_answer());
        other.refresh().await.unwrap();

        h.go_offline();
        tokio::time::sleep(HOUR).await;
        running.refresh().await.unwrap_err();
        running.stop().await;

        let stored = h.stored().await;
        assert_eq!(stored.license_file, None);
        assert_eq!(stored.refusal.unwrap().reason, LicenseReason::Suspended);
    }
}

// The manager calls the store on a thread for blocking work, so a slow store does not stop the other tasks.
#[tokio::test]
async fn a_store_can_block_its_thread() {
    struct SlowStore(StdMutex<Vec<std::thread::ThreadId>>);

    impl LicenseStore for &'static SlowStore {
        fn load(&self) -> Result<Option<Vec<u8>>, StoreError> {
            self.0.lock().unwrap().push(std::thread::current().id());
            Ok(None)
        }

        fn save(&self, _: &[u8]) -> Result<(), StoreError> {
            Ok(())
        }

        fn delete(&self) -> Result<(), StoreError> {
            Ok(())
        }
    }

    static STORE: SlowStore = SlowStore(StdMutex::new(Vec::new()));
    let manager = Harness::new().builder().store(&STORE).build().unwrap();

    manager.start().await;

    let threads = STORE.0.lock().unwrap();
    assert_eq!(threads.len(), 1);
    assert_ne!(threads[0], std::thread::current().id());
}
