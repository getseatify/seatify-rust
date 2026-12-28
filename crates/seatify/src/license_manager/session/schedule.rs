use std::time::Duration;

use time::OffsetDateTime;

use crate::{
    Entitlement, Error, LicenseCheck, LicenseFileContents, LicenseFileMeta, LicenseReason,
    LicenseState, LicenseStatus, ManagedLicense, ManagedTrialRequest, call_signal::CallSignal,
};

use super::{Engine, Run, Session, StoredFile};

// Work that is due within this time runs together with the work that is due now.
pub(in super::super) const DUE_TOLERANCE: Duration = Duration::from_secs(1);

// The clock of the device can change while the schedule waits, so the schedule reads the clock again at least once an
// hour.
const LONGEST_WAIT: Duration = Duration::from_secs(3600);

// The status 429 has no signature. A wrong Retry-After must not stop the validations for good.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(24 * 3600);

/// The next validation runs at the earlier one of both times. An uptime measures a wait, because a change of the clock
/// of the device must not make the wait longer. The date is a date of the license file.
pub(super) struct Refresh {
    pub(super) at: Duration,
    pub(super) date: Option<OffsetDateTime>,
}

pub(super) struct PendingTrial {
    request: ManagedTrialRequest,
    retry_at: Duration,
    can_retry_sooner: bool,
}

impl Refresh {
    pub(super) const NOW: Self = Self {
        at: Duration::ZERO,
        date: None,
    };
}

impl Session {
    pub(super) fn begin_schedule(&mut self) {
        if self.background.as_ref().is_none_or(CallSignal::was_stopped) {
            let (guard, signal) = CallSignal::for_background();
            self.engine.shown.begin_background(guard);
            self.background = Some(signal);
        }
    }

    pub(in super::super) fn end_schedule(&mut self) {
        self.engine.shown.end_background();
        self.background = None;
        self.background_task = None;
        self.set_pending_trial(None);
    }

    pub(super) fn set_pending_trial(&mut self, pending: Option<PendingTrial>) {
        self.engine.shown.set_trial_start_pending(pending.is_some());
        self.pending_trial = pending;
    }

    // A trial start at the first launch often runs before the network is ready. Only a failure that a later try can
    // fix keeps the start pending. An application that drops its call does not want the trial.
    pub(in super::super) async fn try_trial_start(
        &mut self,
        request: ManagedTrialRequest,
        signal: &CallSignal,
    ) -> Result<(), Error> {
        let result = self.begin_trial(request.clone(), signal).await;
        let pending = match &result {
            Err(
                error @ (Error::Network(_) | Error::InvalidSignature | Error::RateLimited { .. }),
            ) if !signal.has_ended() => Some(PendingTrial {
                request,
                retry_at: self
                    .engine
                    .retry_at(error, self.engine.retry_interval, signal),
                can_retry_sooner: !matches!(error, Error::RateLimited { .. }),
            }),
            _ => None,
        };
        if pending.is_some() {
            self.begin_schedule();
        }
        self.set_pending_trial(pending);

        result
    }

    /// The time until the next work and the signal that ends the work. The result is `None` while the schedule does
    /// not run.
    pub(in super::super) fn next_work(&self) -> Option<(Duration, CallSignal)> {
        let signal = self
            .background
            .as_ref()
            .filter(|signal| !signal.was_stopped())?;
        if self.run.is_none() && self.pending_trial.is_none() {
            return None;
        }

        let uptime = self.engine.clock.uptime();
        let trial = self.pending_trial.iter().map(|pending| pending.retry_at);
        let work = self.run.iter().flat_map(|run| self.engine.work_times(run));
        let next = trial.chain(work).min().unwrap_or(Duration::MAX);

        Some((
            next.saturating_sub(uptime).min(LONGEST_WAIT),
            signal.clone(),
        ))
    }

    pub(in super::super) fn handle_network_available(&mut self) {
        if !self.schedule_runs() {
            return;
        }

        let uptime = self.engine.clock.uptime();
        if let Some(run) = &mut self.run {
            let retries = std::mem::take(&mut run.network_retries);
            for time in [
                &mut run.refresh.at,
                &mut run.leases.heartbeat_at,
                &mut run.leases.spawn_at,
                &mut run.leases.process_heartbeat_at,
            ] {
                // The time differs when other work has set it since the failure.
                if retries.contains(time) {
                    *time = uptime.min(*time);
                }
            }
        }
        self.retry_trial_now();
    }

    pub(in super::super) fn handle_active(&mut self) {
        if !self.schedule_runs() {
            return;
        }

        if let Some(run) = &mut self.run
            && self.engine.is_over_process_limit()
        {
            run.leases.spawn_at = Duration::ZERO;
        }
        self.retry_trial_now();
    }

    fn retry_trial_now(&mut self) {
        if let Some(pending) = &mut self.pending_trial
            && pending.can_retry_sooner
        {
            pending.retry_at = self.engine.clock.uptime().min(pending.retry_at);
        }
    }

    fn schedule_runs(&self) -> bool {
        self.background
            .as_ref()
            .is_some_and(|signal| !signal.was_stopped())
    }

    // The state has the result of the work, so the errors of the work are not used.
    pub(in super::super) async fn run_scheduled_work(&mut self, signal: &CallSignal) {
        if let Some(pending) = &self.pending_trial
            && self.engine.is_due(pending.retry_at)
        {
            let request = pending.request.clone();
            let _ = self.try_trial_start(request, signal).await;
            return;
        }

        if let Some(run) = &mut self.run {
            self.engine.run_due_work(run, signal).await;
            let _ = self.engine.store_time(run).await;
        }
    }
}

impl Engine {
    async fn run_due_work(&mut self, run: &mut Run, signal: &CallSignal) {
        let now = self.now();
        if run.expiry_check_at.is_some_and(|date| now >= date) {
            match self.shown.state() {
                // A trial policy has no grace period and always expires, so the trial ends without a request.
                LicenseState::Trial(license) => {
                    run.waits_for_lease = false;
                    self.shown
                        .set_state(LicenseState::TrialEnded(ended_trial(license)));
                }
                LicenseState::Licensed(_)
                    if !matches!(self.shown.last_error(), Some(Error::RateLimited { .. })) =>
                {
                    run.refresh = Refresh::NOW;
                }
                _ => {}
            }
        }

        if self.clock.uptime() >= run.refresh.at || run.refresh.date.is_some_and(|date| now >= date)
        {
            let file = self.check_stored_file(run).await;
            let _ = self.confirm(run, file, signal).await;
        } else if self.is_active(run)
            && let Some(license) = run.confirmed.clone()
        {
            let _ = self.grant(run, license, signal).await;
        }
    }

    fn work_times(&self, run: &Run) -> Vec<Duration> {
        let uptime = self.clock.uptime();
        let leases = &run.leases;
        let has_heartbeats = run.stored.heartbeat_seconds.is_some();
        let has_processes = run.stored.process_heartbeat_seconds.is_some();

        let mut times = vec![run.refresh.at];
        times.extend(run.refresh.date.map(|date| self.uptime_at(date)));
        if self.is_active(run) {
            times.extend(has_heartbeats.then_some(leases.heartbeat_at));
            times.extend(has_processes.then_some(if leases.spawned {
                leases.process_heartbeat_at
            } else {
                leases.spawn_at
            }));
        }
        if self.shown.state().grants_access() {
            // A time that has passed has already had its effect on the state.
            let ends = [
                has_heartbeats.then_some(leases.device_ends_at),
                has_processes.then_some(leases.process_ends_at),
                run.expiry_check_at.map(|date| self.uptime_at(date)),
            ];
            times.extend(ends.into_iter().flatten().filter(|end| *end > uptime));
        }

        times
    }

    fn uptime_at(&self, date: OffsetDateTime) -> Duration {
        let wait = Duration::try_from(date - self.now()).unwrap_or_default();

        self.clock.uptime().saturating_add(wait)
    }

    // The heartbeats and the spawn run only in these states. In every other state, only a validation can give the
    // access back.
    fn is_active(&self, run: &Run) -> bool {
        let state = self.shown.state();

        state.grants_access()
            || self.is_over_process_limit()
            || matches!(state, LicenseState::Unverified(_)) && run.waits_for_lease
    }

    pub(super) fn is_over_process_limit(&self) -> bool {
        matches!(
            self.shown.state(),
            LicenseState::Refused {
                reason: LicenseReason::ProcessLimitReached,
                ..
            }
        )
    }

    // After the status 429, Seatify refuses each request until Retry-After has passed. When only the call of the
    // application has ended, the network can still work, so the schedule sends the request immediately.
    fn retry_at(&self, error: &Error, wait: Duration, signal: &CallSignal) -> Duration {
        let wait = match error {
            Error::RateLimited { retry_after } => {
                wait.max(retry_after.unwrap_or_default().min(MAX_RETRY_AFTER))
            }
            _ if signal.has_ended() => Duration::ZERO,
            _ => wait,
        };

        self.clock.uptime().saturating_add(wait)
    }

    // A lease lasts for the interval and the grace. A request that failed is sent again after a quarter of the
    // interval, so a short outage does not end the lease.
    pub(super) fn lease_retry_at(
        &self,
        run: &mut Run,
        error: &Error,
        interval_seconds: Option<u64>,
        signal: &CallSignal,
    ) -> Duration {
        let wait =
            interval_seconds.map_or(Duration::MAX, |seconds| Duration::from_secs(seconds) / 4);

        self.run_retry_at(run, error, wait.min(self.retry_interval), signal)
    }

    fn run_retry_at(
        &self,
        run: &mut Run,
        error: &Error,
        wait: Duration,
        signal: &CallSignal,
    ) -> Duration {
        let retry_at = self.retry_at(error, wait, signal);
        if matches!(error, Error::Network(_)) {
            let uptime = self.clock.uptime();
            run.network_retries.retain(|time| *time > uptime);
            run.network_retries.push(retry_at);
        }

        retry_at
    }

    // The stored file grants access until its expiry. The next try after a failed validation runs right after that
    // second, so the state does not grant access for longer.
    pub(super) fn plan_validation_retry(
        &self,
        run: &mut Run,
        error: &Error,
        file: &StoredFile,
        signal: &CallSignal,
    ) {
        let file_expires_at = match file {
            StoredFile::Checked { license, check } if check.valid => {
                license.license_file_expires_at
            }
            _ => None,
        };

        run.refresh = Refresh {
            at: self.run_retry_at(run, error, self.retry_interval, signal),
            date: file_expires_at
                .filter(|_| !matches!(error, Error::RateLimited { .. }))
                .map(|expires_at| later(expires_at, DUE_TOLERANCE)),
        };
    }

    pub(super) fn plan_refresh(
        &self,
        run: &mut Run,
        check_out_error: Option<&Error>,
        signal: &CallSignal,
    ) {
        run.refresh = self.regular_refresh();
        match (self.stored_file_contents(run), check_out_error) {
            (Some(file), _) if self.now() < renewal_time(&file.meta) => {
                run.refresh.date = Some(renewal_time(&file.meta));
            }
            // Without a license file, a start without a network is unverified. A file that is due for renewal expires
            // soon.
            (_, Some(error)) => {
                run.refresh.at = self.run_retry_at(run, error, self.retry_interval, signal);
            }
            // The new file failed a check, and another check-out gives the same file.
            (Some(file), None) => {
                let retry_at = later(self.now(), self.retry_interval);
                run.refresh.date = Some(file.meta.expires_at.max(retry_at));
            }
            (None, None) => {}
        }
    }

    pub(super) fn regular_refresh(&self) -> Refresh {
        Refresh {
            at: self.clock.uptime().saturating_add(self.refresh_interval),
            date: None,
        }
    }

    // The status of a license changes at its expiry date and again at the end of its grace period, so the license is
    // checked again at each of these times. A check after a time moves verified_at past it or changes the status, so
    // the same time is not due twice.
    pub(super) fn expiry_check_date(
        &self,
        run: &Run,
        license: &ManagedLicense,
    ) -> Option<OffsetDateTime> {
        let expires_at = license.expires_at?;
        if run.stored.trial {
            return Some(expires_at);
        }

        match license.status {
            LicenseStatus::Active => Some(expires_at).filter(|date| *date > license.verified_at),
            LicenseStatus::Grace => self
                .stored_file_contents(run)
                .and_then(|file| file.expiration.grace_period)
                .map(|grace_period| later(expires_at, grace_period))
                .filter(|date| *date > license.verified_at)
                // Only a license file has the length of the grace period.
                .or_else(|| Some(later(license.verified_at, self.retry_interval))),
            _ => None,
        }
    }

    // A stored file that still shows the license as the validation shows it is kept, so most starts send no check-out
    // and write no new file.
    pub(super) fn needs_new_license_file(&self, run: &Run, check: &LicenseCheck) -> bool {
        let Some(file) = self.stored_file_contents(run) else {
            return true;
        };
        let now = self.now();

        now >= later(file.meta.issued_at, self.refresh_interval)
            || now >= renewal_time(&file.meta)
            || !shows_same_license(&file, check)
    }

    fn stored_file_contents(&self, run: &Run) -> Option<LicenseFileContents> {
        let license_file = run.stored.license_file.as_ref()?;

        self.open(license_file, &run.stored.license_key).ok()
    }
}

pub(super) fn ended_trial(license: ManagedLicense) -> ManagedLicense {
    ManagedLicense {
        status: LicenseStatus::Expired,
        expired: true,
        ..license
    }
}

// A license file is renewed when a quarter of its lifetime is left, so a short outage before its expiry does not end
// the access.
fn renewal_time(file: &LicenseFileMeta) -> OffsetDateTime {
    file.expires_at - (file.expires_at - file.issued_at) / 4
}

// A long grace period or a long interval can give a date after the latest date of the crate `time`.
fn later(date: OffsetDateTime, wait: Duration) -> OffsetDateTime {
    date.saturating_add(time::Duration::try_from(wait).unwrap_or(time::Duration::MAX))
}

fn shows_same_license(file: &LicenseFileContents, check: &LicenseCheck) -> bool {
    // An older License API writes no process settings into the file. A new file can have them only when the policy
    // tracks processes, so a file without them is otherwise kept.
    let has_same_processes = match &file.process_heartbeat {
        Some(settings) => check.process_heartbeat.as_ref() == Some(settings),
        None => !check
            .process_heartbeat
            .as_ref()
            .is_some_and(|settings| settings.tracked),
    };

    has_same_processes
        && check.heartbeat.as_ref() == Some(&file.heartbeat)
        && check.limits.as_ref() == Some(&file.limits)
        && check.license.as_ref().is_some_and(|license| {
            license.id == file.license.id
                && license.name == file.license.name
                && license.trial == file.license.trial
                && license.expires_at == file.license.expires_at
        })
        && sorted(&check.entitlements) == sorted(&file.entitlements)
}

fn sorted(entitlements: &[Entitlement]) -> Vec<&Entitlement> {
    let mut entitlements: Vec<_> = entitlements.iter().collect();
    entitlements.sort_by(|a, b| a.code.cmp(&b.code));

    entitlements
}
