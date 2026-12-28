use time::{Duration, macros::datetime};

use super::*;

const ISSUED_AT: OffsetDateTime = datetime!(2027-01-15 08:00 UTC);
const FILE_EXPIRES_AT: OffsetDateTime = datetime!(2027-02-14 08:00 UTC);
const LICENSE_EXPIRES_AT: OffsetDateTime = datetime!(2027-02-01 00:00 UTC);

fn contents(strategy: ExpirationStrategy) -> LicenseFileContents {
    LicenseFileContents {
        meta: LicenseFileMeta {
            issued_at: ISSUED_AT,
            expires_at: FILE_EXPIRES_AT,
            ttl: Duration::days(30).unsigned_abs(),
            scope: None,
        },
        license: LicenseFileLicense {
            id: "lic0000000000001".into(),
            name: None,
            key_hash: String::new(),
            expires_at: Some(LICENSE_EXPIRES_AT),
            activated_at: None,
            status: LicenseStatus::Active,
            expired: false,
            trial: false,
        },
        limits: Limits {
            max_devices: None,
            max_seats: None,
            max_processes: None,
        },
        entitlements: Vec::new(),
        heartbeat: HeartbeatSettings {
            required: false,
            interval: None,
            grace: None,
        },
        process_heartbeat: None,
        expiration: LicenseFileExpiration {
            strategy,
            grace_period: None,
        },
    }
}

fn without_expiry() -> LicenseFileContents {
    let mut contents = contents(ExpirationStrategy::Expire);
    contents.license.expires_at = None;
    contents
}

fn with_grace(grace_period: std::time::Duration) -> LicenseFileContents {
    let mut contents = contents(ExpirationStrategy::Expire);
    contents.expiration.grace_period = Some(grace_period);
    contents
}

fn result(valid: bool, status: LicenseStatus, latest_seen_at: OffsetDateTime) -> LicenseFileCheck {
    LicenseFileCheck {
        valid,
        expired: status == LicenseStatus::Expired,
        status,
        reason: (!valid).then_some(LicenseReason::Expired),
        latest_seen_at,
    }
}

#[test]
fn the_status_follows_the_expiry_the_grace_period_and_the_rule() {
    use LicenseStatus::{Active, Expired, Grace};

    let second = Duration::SECOND;
    let week = Duration::WEEK;
    let expire = || contents(ExpirationStrategy::Expire);
    let at_expiry = LICENSE_EXPIRES_AT;
    let one_week = || with_grace(week.unsigned_abs());

    for (case, contents, now, valid, status) in [
        ("no expiry", without_expiry(), FILE_EXPIRES_AT, true, Active),
        (
            "before the expiry",
            expire(),
            at_expiry - second,
            true,
            Active,
        ),
        (
            "the grace period starts",
            one_week(),
            at_expiry,
            true,
            Grace,
        ),
        (
            "the grace period lasts",
            one_week(),
            at_expiry + week - second,
            true,
            Grace,
        ),
        (
            "the grace period ended",
            one_week(),
            at_expiry + week,
            false,
            Expired,
        ),
        (
            "a very long grace period",
            with_grace(std::time::Duration::MAX),
            at_expiry,
            true,
            Grace,
        ),
        ("Expire", expire(), at_expiry, false, Expired),
        (
            "Keep access",
            contents(ExpirationStrategy::KeepAccess),
            at_expiry,
            true,
            Expired,
        ),
        (
            "Perpetual fallback",
            contents(ExpirationStrategy::PerpetualFallback),
            at_expiry,
            true,
            Expired,
        ),
        (
            "a new rule",
            contents(ExpirationStrategy::Unknown("a_new_rule".into())),
            at_expiry,
            false,
            Expired,
        ),
    ] {
        assert_eq!(
            contents.check_at(now, None).unwrap(),
            result(valid, status, now),
            "{case}"
        );
    }
}

#[test]
fn the_later_time_decides() {
    use LicenseStatus::{Active, Expired};

    let seen = ISSUED_AT + Duration::DAY;
    let minute = Duration::MINUTE;
    let after_expiry = LICENSE_EXPIRES_AT + minute;

    for (now, latest_seen_at, expected) in [
        (seen - 5 * minute, Some(seen), result(true, Active, seen)),
        (ISSUED_AT - minute, None, result(true, Active, ISSUED_AT)),
        (
            ISSUED_AT - minute,
            Some(ISSUED_AT - Duration::DAY),
            result(true, Active, ISSUED_AT),
        ),
        (
            LICENSE_EXPIRES_AT - minute,
            Some(after_expiry),
            result(false, Expired, after_expiry),
        ),
    ] {
        let check = contents(ExpirationStrategy::Expire).check_at(now, latest_seen_at);
        assert_eq!(check.unwrap(), expected);
    }
}

#[test]
fn an_expired_file_is_refused_under_every_rule() {
    let minute = Duration::MINUTE;
    for (now, latest_seen_at) in [
        (FILE_EXPIRES_AT + Duration::SECOND, None),
        (FILE_EXPIRES_AT - minute, Some(FILE_EXPIRES_AT + minute)),
    ] {
        let result = contents(ExpirationStrategy::KeepAccess).check_at(now, latest_seen_at);
        assert!(
            matches!(result, Err(Error::LicenseFileExpired { expires_at }) if expires_at == FILE_EXPIRES_AT),
            "{result:?}"
        );
    }
}

#[test]
fn a_clock_that_moved_back_is_refused() {
    let seen = ISSUED_AT + Duration::DAY;
    for (now, latest_seen_at, expected) in [
        (seen - Duration::seconds(301), Some(seen), seen),
        (ISSUED_AT - Duration::seconds(301), None, ISSUED_AT),
        (OffsetDateTime::UNIX_EPOCH, None, ISSUED_AT),
    ] {
        let result = without_expiry().check_at(now, latest_seen_at);
        assert!(
            matches!(result, Err(Error::ClockMovedBack { latest_seen_at }) if latest_seen_at == expected),
            "{result:?}"
        );
    }
}

#[test]
fn an_extreme_date_does_not_panic() {
    let last = datetime!(9999-12-31 23:59:59 UTC);
    let first = datetime!(-9999-01-01 00:00 UTC);
    let mut contents = with_grace(std::time::Duration::MAX);
    contents.license.expires_at = Some(last);

    assert!(contents.check_at(ISSUED_AT, None).unwrap().valid);
    assert!(contents.check_at(last, None).is_err());
    assert!(contents.check_at(first, Some(last)).is_err());
}

#[test]
fn the_default_time_is_the_clock_of_the_device() {
    let mut contents = without_expiry();
    contents.meta.issued_at = datetime!(2020-01-01 00:00 UTC);
    contents.meta.expires_at = datetime!(9999-01-01 00:00 UTC);

    let before = OffsetDateTime::now_utc();
    let seen = contents.check(None).unwrap().latest_seen_at;

    assert!(before <= seen && seen <= OffsetDateTime::now_utc());
}
