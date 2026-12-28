use std::{sync::Arc, time::Duration};

use time::OffsetDateTime;
use tokio::time::{Instant, timeout_at};

use crate::{
    ActivateRequest, ClaimRequest, Error, ImportLicenseRequest, LicenseCheck, LicenseClient,
    LicenseFileAlgorithm, LicenseFileCheck, LicenseFileContents, LicenseReason, LicenseRequest,
    LicenseState, ManagedLicense, ManagedTrialRequest, ProcessRequest, StartTrialRequest,
    call_signal::CallSignal,
    clock::Clock,
    license_file::open,
    stored_license::{StoredLicense, StoredLicenses, StoredRefusal},
};

use self::schedule::{PendingTrial, Refresh, ended_trial};
use super::{background::BackgroundTask, shown::Shown};

pub(super) use self::schedule::DUE_TOLERANCE;

mod schedule;

/// The work of the manager. Only the call that has its turn uses it.
pub(super) struct Session {
    engine: Engine,
    run: Option<Run>,
    pending_trial: Option<PendingTrial>,

    // The signal ends the work of the schedule. It is `None` while the schedule does not run.
    background: Option<CallSignal>,
    pub(super) background_task: Option<BackgroundTask>,
}

struct Engine {
    client: LicenseClient,
    algorithm: Option<LicenseFileAlgorithm>,
    store: StoredLicenses,
    clock: Arc<dyn Clock>,
    shown: Arc<Shown>,
    refresh_interval: Duration,
    retry_interval: Duration,
    anchor: TimeAnchor,
}

struct TimeAnchor {
    date: OffsetDateTime,
    uptime: Duration,
}

/// The stored license and the leases that Seatify confirmed since the manager loaded or stored it.
struct Run {
    stored: StoredLicense,
    confirmed: Option<ManagedLicense>,
    leases: Leases,
    last_failure: Option<Error>,
    refresh: Refresh,
    expiry_check_at: Option<OffsetDateTime>,
    waits_for_lease: bool,

    // The times of the next tries after a failure of the network.
    network_retries: Vec<Duration>,
}

// Each time is an uptime, because a change of the clock of the device must not move the end of a lease. The time
// zero is due, and a lease that ends at zero has ended.
#[derive(Default)]
struct Leases {
    heartbeat_at: Duration,
    device_ends_at: Duration,
    spawned: bool,
    spawn_at: Duration,
    process_heartbeat_at: Duration,
    process_ends_at: Duration,
}

enum StoredFile {
    Missing,
    Unusable(Error),
    Checked {
        license: Box<ManagedLicense>,
        check: LicenseFileCheck,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LeaseStep {
    /// The request confirmed the run, or it was not needed, or it did not reach Seatify.
    Continue,

    /// A refusal decided the state.
    Refused,

    /// The claim after a lost lease did not reach Seatify. A spawn would answer `not_claimed`, and that would look
    /// like a refusal.
    ClaimFailed,
}

impl Run {
    fn new(stored: StoredLicense, refresh: Refresh) -> Self {
        Self {
            stored,
            confirmed: None,
            leases: Leases::default(),
            last_failure: None,
            refresh,
            expiry_check_at: None,
            waits_for_lease: false,
            network_retries: Vec::new(),
        }
    }

    fn license_request(&self) -> LicenseRequest {
        LicenseRequest::new(&self.stored.license_key)
    }

    fn process_request(&self) -> ProcessRequest {
        ProcessRequest::new(&self.stored.license_key)
    }

    fn claim_request(&self) -> ClaimRequest {
        let mut request = ClaimRequest::new(&self.stored.license_key);
        request.user.clone_from(&self.stored.user);
        request
    }
}

impl Session {
    pub(super) fn new(
        client: LicenseClient,
        algorithm: Option<LicenseFileAlgorithm>,
        store: StoredLicenses,
        clock: Arc<dyn Clock>,
        shown: Arc<Shown>,
        refresh_interval: Duration,
        retry_interval: Duration,
    ) -> Self {
        let anchor = TimeAnchor {
            date: clock.now(),
            uptime: clock.uptime(),
        };

        Self {
            engine: Engine {
                client,
                algorithm,
                store,
                clock,
                shown,
                refresh_interval,
                retry_interval,
                anchor,
            },
            run: None,
            pending_trial: None,
            background: None,
            background_task: None,
        }
    }

    pub(super) fn clock(&self) -> Arc<dyn Clock> {
        self.engine.clock.clone()
    }

    pub(super) async fn start(&mut self, signal: &CallSignal) {
        self.begin_schedule();
        self.end_run();
        let stored = match self.engine.store.load().await {
            Ok(Some(stored)) => stored,
            Ok(None) => {
                self.engine.shown.set_state(LicenseState::Unlicensed);
                return;
            }
            Err(error) => {
                self.engine
                    .shown
                    .set_state(LicenseState::StorageUnavailable(error));
                return;
            }
        };

        let (engine, run) = self.begin_run(stored);
        match engine.check_stored_file(run).await {
            StoredFile::Checked { license, check } if check.valid => {
                if engine.persist(run).await.is_err() {
                    return;
                }
                // A license file cannot show a suspension or a release. The validation right after the start lets a
                // revocation reach a device that has a network.
                run.refresh = Refresh::NOW;
                // The state has the result.
                let _ = engine.grant(run, *license, signal).await;
            }
            file => {
                let _ = engine.confirm(run, file, signal).await;
            }
        }
    }

    pub(super) async fn activate(
        &mut self,
        request: ActivateRequest,
        signal: &CallSignal,
    ) -> Result<(), Error> {
        self.set_pending_trial(None);
        let engine = &mut self.engine;
        let license_key = normalized_license_key(&request.license_key);
        let mut claim = ClaimRequest::new(&license_key);
        claim.user.clone_from(&request.user);

        let sent_at = engine.clock.uptime();
        let check = signal.send(engine.client.claim(claim)).await?;
        engine.anchor_time(check.signed_at);
        if !check.valid {
            return Err(refusal_error(check.reason));
        }

        let stored = StoredLicense::new(license_key, request.user, check.signed_at);
        self.take_over(stored, &check, sent_at, signal).await
    }

    async fn begin_trial(
        &mut self,
        request: ManagedTrialRequest,
        signal: &CallSignal,
    ) -> Result<(), Error> {
        let engine = &mut self.engine;
        // The application can start a trial before the start has loaded the stored license.
        let current = engine.store.load().await?;
        if current.as_ref().is_some_and(|current| !current.trial) {
            return Err(Error::LicenseAlreadyStored);
        }

        let mut start = StartTrialRequest::new();
        start.user.clone_from(&request.user);
        let sent_at = engine.clock.uptime();
        let trial = signal.send(engine.client.start_trial(start)).await?;
        let check = trial.check;
        engine.anchor_time(check.signed_at);
        let Some(license_key) = trial.license_key else {
            return Err(refusal_error(check.reason));
        };

        let license_key = normalized_license_key(&license_key);
        let stored_user = current
            .filter(|current| current.license_key == license_key)
            .and_then(|current| current.user);
        let user = request.user.or(stored_user);
        let mut stored = StoredLicense::new(license_key, user, check.signed_at);
        stored.trial = true;
        if check.valid {
            return self.take_over(stored, &check, sent_at, signal).await;
        }

        let reason = check.reason.clone().ok_or(Error::UnreadableAnswer)?;
        stored.apply_settings(&check);
        engine.store.save(&stored).await?;
        self.begin_schedule();
        let (engine, run) = self.begin_run(stored);
        engine.shown.set_last_error(None);
        engine.refuse(run, reason, Some(&check)).await
    }

    pub(super) async fn import_license(
        &mut self,
        request: ImportLicenseRequest,
        signal: &CallSignal,
    ) -> Result<(), Error> {
        self.set_pending_trial(None);
        let engine = &mut self.engine;
        // The application can call this method before the start has loaded the stored license.
        if engine.store.load().await?.is_some() {
            return Err(Error::LicenseAlreadyStored);
        }

        let now = engine.now();
        let license_key = normalized_license_key(&request.license_key);
        let contents = engine.open(&request.license_file, &license_key)?;
        let check = contents.check_at(now, request.latest_seen_at)?;
        if !check.valid {
            return Err(refusal_error(check.reason));
        }

        let mut stored = StoredLicense::new(license_key, request.user, check.latest_seen_at);
        stored.license_file = Some(request.license_file);
        stored.apply_file_settings(&contents);
        engine.store.save(&stored).await?;

        let license = license_from_file(&stored, contents, &check);
        self.begin_schedule();
        let (engine, run) = self.begin_run(stored);
        run.refresh = Refresh::NOW;
        engine.shown.set_last_error(None);

        engine.grant(run, license, signal).await
    }

    pub(super) async fn refresh(&mut self, signal: &CallSignal) -> Result<(), Error> {
        let Some(run) = &mut self.run else {
            return Ok(());
        };
        // The user can have closed another copy of the application since the last spawn.
        run.leases.spawn_at = Duration::ZERO;
        let file = self.engine.check_stored_file(run).await;

        self.engine.confirm(run, file, signal).await
    }

    pub(super) async fn release(&mut self, signal: &CallSignal) -> Result<(), Error> {
        self.set_pending_trial(None);
        let Some(run) = &mut self.run else {
            return Ok(());
        };

        if !run.stored.trial {
            let request = self.engine.client.release(run.license_request());
            let release = signal.send(request).await?;
            // The device holds no slot after these reasons. ReleaseNotAllowed means that the license is a trial
            // license, although the stored license does not show it.
            let holds_no_slot = matches!(
                release.reason,
                Some(
                    LicenseReason::NotClaimed
                        | LicenseReason::LicenseNotFound
                        | LicenseReason::ReleaseNotAllowed
                )
            );
            if !release.released && !holds_no_slot {
                self.engine.trust(run, release.signed_at);
                self.engine.persist(run).await?;
                return Err(refusal_error(release.reason));
            }
        }

        self.forget().await
    }

    pub(super) async fn forget(&mut self) -> Result<(), Error> {
        self.set_pending_trial(None);
        if let Err(error) = self.engine.store.delete().await {
            self.engine
                .shown
                .set_state(LicenseState::StorageUnavailable(error.clone()));
            return Err(error);
        }
        self.end_run();
        self.engine.shown.set_last_error(None);
        self.engine.shown.set_state(LicenseState::Unlicensed);

        Ok(())
    }

    pub(super) async fn stop(&mut self, signal: &CallSignal, deadline: Instant) {
        self.end_schedule();
        let Some(run) = &mut self.run else {
            return;
        };

        // A failure of these steps is not shown, because the program ends. A request that fails is not sent again,
        // because the slot is free when its lease ends.
        let _ = self.engine.store_time(run).await;
        let client = &self.engine.client;
        if run.stored.heartbeat_seconds.is_some() {
            let request = client.release(run.license_request());
            let _ = timeout_at(deadline, signal.send(request)).await;
        } else if run.leases.spawned {
            let request = client.exit_process(run.process_request());
            let _ = timeout_at(deadline, signal.send(request)).await;
        }
        run.leases = Leases::default();
    }

    // The license passed its claim or its trial start.
    async fn take_over(
        &mut self,
        mut stored: StoredLicense,
        check: &LicenseCheck,
        sent_at: Duration,
        signal: &CallSignal,
    ) -> Result<(), Error> {
        let engine = &mut self.engine;
        stored.apply_settings(check);

        let mut check_out_error = None;
        if engine.algorithm.is_some() {
            let request = LicenseRequest::new(&stored.license_key);
            match signal.send(engine.client.check_out(request)).await {
                Ok(check_out) => {
                    engine.anchor_time(check_out.signed_at);
                    stored.latest_seen_at = check_out.signed_at;
                    if let Some(license_file) = check_out.license_file.filter(|_| check_out.valid) {
                        engine.open(&license_file, &stored.license_key)?;
                        stored.license_file = Some(license_file);
                    } else if check_out.reason != Some(LicenseReason::OfflineValidationNotEnabled) {
                        return Err(refusal_error(check_out.reason));
                    }
                }
                // The license also works without a file, so an error of the check-out does not stop the activation.
                Err(error) => check_out_error = Some(error),
            }
        }

        let license = engine.license_from_check(&stored, check)?;
        engine.store.save(&stored).await?;
        self.begin_schedule();
        let (engine, run) = self.begin_run(stored);
        engine.shown.set_last_error(None);
        engine.mark_claimed(run, check, sent_at);
        engine.plan_refresh(run, check_out_error.as_ref(), signal);

        engine.grant(run, license, signal).await
    }

    fn begin_run(&mut self, stored: StoredLicense) -> (&mut Engine, &mut Run) {
        self.engine
            .shown
            .set_license(Some((stored.license_key.clone(), stored.user.clone())));

        let refresh = self.engine.regular_refresh();

        (&mut self.engine, self.run.insert(Run::new(stored, refresh)))
    }

    fn end_run(&mut self) {
        self.run = None;
        self.engine.shown.set_license(None);
    }
}

impl Engine {
    // Every failure except a storage failure falls back to the stored license file. An answer that fails its
    // signature check, such as an answer from a captive portal, is handled like a network error.
    async fn confirm(
        &mut self,
        run: &mut Run,
        file: StoredFile,
        signal: &CallSignal,
    ) -> Result<(), Error> {
        let Err(error) = self.validate(run, signal).await else {
            return Ok(());
        };
        if matches!(error, Error::StorageUnavailable(_)) || signal.was_stopped() {
            return Err(error);
        }

        self.shown.set_last_error(Some(error.clone()));
        self.plan_validation_retry(run, &error, &file, signal);
        if !matches!(&file, StoredFile::Checked { check, .. } if check.valid) {
            run.waits_for_lease = false;
        }
        match file {
            StoredFile::Checked { license, check } => {
                if let Err(error) = self.store_time(run).await {
                    self.shown
                        .set_state(LicenseState::StorageUnavailable(error.clone()));
                    return Err(error);
                }
                if check.valid {
                    self.grant_without_network(run, *license, &error, signal);
                } else {
                    let reason = check.reason.unwrap_or(LicenseReason::Expired);
                    self.shown
                        .set_state(refusal_state(reason, Some(*license), run.stored.trial));
                }
            }
            StoredFile::Unusable(file_error) => {
                self.show_unverified(run, file_error);
            }
            StoredFile::Missing => self.show_unverified(run, error.clone()),
        }

        Err(error)
    }

    fn show_unverified(&self, run: &Run, error: Error) {
        let stored = &run.stored;
        self.shown.set_state(match stored.refusal.clone() {
            Some(StoredRefusal { reason, license }) => refusal_state(
                reason,
                license.map(|license| license.into_managed(stored)),
                stored.trial,
            ),
            None => LicenseState::Unverified(error),
        });
    }

    async fn validate(&mut self, run: &mut Run, signal: &CallSignal) -> Result<(), Error> {
        let mut check = signal
            .send(self.client.validate(run.license_request()))
            .await?;
        self.trust(run, check.signed_at);

        // Under a policy with heartbeats, NotClaimed means that the lease ended while the application did not run.
        // Without heartbeats, it means that the device was released, and the device must not take its slot again.
        if lost_its_lease(&check) {
            let sent_at = self.clock.uptime();
            check = signal.send(self.client.claim(run.claim_request())).await?;
            self.trust(run, check.signed_at);
            if check.valid {
                self.mark_claimed(run, &check, sent_at);
            }
        }

        run.stored.apply_settings(&check);
        run.refresh = self.regular_refresh();
        if !check.valid {
            let reason = check.reason.clone().ok_or(Error::UnreadableAnswer)?;
            self.shown.set_last_error(None);
            return self.refuse(run, reason, Some(&check)).await;
        }

        // The validation decides the state. A check-out that fails keeps the stored file until a later check-out
        // replaces it.
        let mut check_out_error = None;
        let mut file_error = None;
        if self.algorithm.is_some() && self.needs_new_license_file(run, &check) {
            match signal
                .send(self.client.check_out(run.license_request()))
                .await
            {
                Ok(check_out) => {
                    self.trust(run, check_out.signed_at);
                    if let Some(license_file) = check_out.license_file.filter(|_| check_out.valid) {
                        match self.open(&license_file, &run.stored.license_key) {
                            Ok(_) => run.stored.license_file = Some(license_file),
                            Err(error) => file_error = Some(error),
                        }
                    } else if check_out.reason == Some(LicenseReason::OfflineValidationNotEnabled) {
                        run.stored.license_file = None;
                    } else {
                        let reason = check_out.reason.ok_or(Error::UnreadableAnswer)?;
                        self.shown.set_last_error(None);
                        return self.refuse(run, reason, None).await;
                    }
                }
                Err(error) => check_out_error = Some(error),
            }
        }

        let license = self.license_from_check(&run.stored, &check)?;
        self.plan_refresh(run, check_out_error.as_ref(), signal);
        self.persist(run).await?;
        self.shown.set_last_error(check_out_error.or(file_error));

        self.grant(run, license, signal).await
    }

    // Only a confirmed license reaches this method. The state becomes licensed only after the heartbeat and the
    // spawn that are due, so a copy over the process limit is never licensed.
    async fn grant(
        &mut self,
        run: &mut Run,
        license: ManagedLicense,
        signal: &CallSignal,
    ) -> Result<(), Error> {
        run.confirmed = Some(license);
        if run.stored.refusal.take().is_some() {
            self.persist(run).await?;
        }

        let mut step = self.send_heartbeat_if_due(run, signal).await?;
        if step == LeaseStep::Continue {
            step = self.keep_process_alive(run, signal).await?;
        }
        // The stop ended the requests, so their failure says nothing about the lease.
        if step == LeaseStep::Refused || signal.was_stopped() {
            return Ok(());
        }

        if self.lease_has_ended(run) {
            let error = run
                .last_failure
                .clone()
                .unwrap_or_else(|| Error::network("the lease of this run is not confirmed"));
            self.wait_for_lease(run, error);
        } else {
            self.show_access(run);
        }

        Ok(())
    }

    // The License API cannot be reached, so the heartbeat and the spawn wait for their next try. A start without a
    // network then does not wait for more requests that fail.
    fn grant_without_network(
        &self,
        run: &mut Run,
        license: ManagedLicense,
        error: &Error,
        signal: &CallSignal,
    ) {
        run.confirmed = Some(license);
        let heartbeat_seconds = run.stored.heartbeat_seconds;
        if heartbeat_seconds.is_some() && self.is_due(run.leases.heartbeat_at) {
            run.leases.heartbeat_at = self.lease_retry_at(run, error, heartbeat_seconds, signal);
        }
        let process_seconds = run.stored.process_heartbeat_seconds;
        if process_seconds.is_some() && !run.leases.spawned {
            if self.is_due(run.leases.spawn_at) {
                run.leases.spawn_at = self.lease_retry_at(run, error, process_seconds, signal);
            }
            if self.is_over_process_limit() {
                return;
            }
        }

        if self.lease_has_ended(run) {
            self.wait_for_lease(run, error.clone());
        } else {
            self.show_access(run);
        }
    }

    fn wait_for_lease(&self, run: &mut Run, error: Error) {
        run.waits_for_lease = true;
        self.shown.set_state(LicenseState::Unverified(error));
    }

    fn show_access(&self, run: &mut Run) {
        if let Some(license) = run.confirmed.clone() {
            run.waits_for_lease = false;
            run.expiry_check_at = self.expiry_check_date(run, &license);
            self.shown.set_state(if run.stored.trial {
                LicenseState::Trial(license)
            } else {
                LicenseState::Licensed(license)
            });
        }
    }

    // Under a policy with heartbeats or with processes, Seatify confirms each run through a lease. A license file
    // cannot show that the lease still runs, so the file grants access only until the last confirmed lease ends.
    // Otherwise a user who blocks the License API could run any number of copies, or a device whose slot was released.
    fn lease_has_ended(&self, run: &Run) -> bool {
        let uptime = self.clock.uptime();

        run.stored.heartbeat_seconds.is_some() && uptime >= run.leases.device_ends_at
            || run.stored.process_heartbeat_seconds.is_some()
                && uptime >= run.leases.process_ends_at
    }

    async fn send_heartbeat_if_due(
        &mut self,
        run: &mut Run,
        signal: &CallSignal,
    ) -> Result<LeaseStep, Error> {
        if run.stored.heartbeat_seconds.is_none() || !self.is_due(run.leases.heartbeat_at) {
            return Ok(LeaseStep::Continue);
        }

        let sent_at = self.clock.uptime();
        let request = self.client.heartbeat(run.license_request());
        let check = match signal.send(request).await {
            Ok(check) => check,
            Err(error) => {
                run.leases.heartbeat_at =
                    self.lease_retry_at(run, &error, run.stored.heartbeat_seconds, signal);
                run.last_failure = Some(error);
                return Ok(LeaseStep::Continue);
            }
        };
        self.record_answer(run, &check).await?;

        if check.valid {
            self.mark_device_alive(run, &check, sent_at);
            return Ok(LeaseStep::Continue);
        }
        if lost_its_lease(&check) {
            return self.claim_again(run, signal).await;
        }
        if check.reason == Some(LicenseReason::HeartbeatNotRequired) {
            return Ok(LeaseStep::Continue);
        }
        self.refuse_lease(run, check).await
    }

    async fn keep_process_alive(
        &mut self,
        run: &mut Run,
        signal: &CallSignal,
    ) -> Result<LeaseStep, Error> {
        if run.stored.process_heartbeat_seconds.is_none() {
            return Ok(LeaseStep::Continue);
        }
        if !run.leases.spawned {
            if self.is_due(run.leases.spawn_at) {
                return self.spawn(run, signal, false).await;
            }
            return Ok(if self.is_over_process_limit() {
                LeaseStep::Refused
            } else {
                LeaseStep::Continue
            });
        }
        if !self.is_due(run.leases.process_heartbeat_at) {
            return Ok(LeaseStep::Continue);
        }

        let sent_at = self.clock.uptime();
        let request = self.client.process_heartbeat(run.process_request());
        let check = match signal.send(request).await {
            Ok(check) => check,
            Err(error) => {
                run.leases.process_heartbeat_at =
                    self.lease_retry_at(run, &error, run.stored.process_heartbeat_seconds, signal);
                run.last_failure = Some(error);
                return Ok(LeaseStep::Continue);
            }
        };
        self.record_answer(run, &check).await?;

        if check.valid {
            self.mark_process_alive(run, &check, sent_at);
            return Ok(LeaseStep::Continue);
        }
        if check.reason == Some(LicenseReason::ProcessNotSpawned) {
            run.leases.spawned = false;
            return self.spawn(run, signal, false).await;
        }
        if lost_its_lease(&check) {
            return match self.claim_again(run, signal).await? {
                LeaseStep::Continue => self.spawn(run, signal, true).await,
                step => Ok(step),
            };
        }
        if check.reason == Some(LicenseReason::ProcessTrackingNotEnabled) {
            run.leases.spawned = false;
            return Ok(LeaseStep::Continue);
        }
        self.refuse_lease(run, check).await
    }

    async fn spawn(
        &mut self,
        run: &mut Run,
        signal: &CallSignal,
        mut has_claimed: bool,
    ) -> Result<LeaseStep, Error> {
        loop {
            let sent_at = self.clock.uptime();
            let request = self.client.spawn_process(run.process_request());
            let check = match signal.send(request).await {
                Ok(check) => check,
                Err(error) => {
                    run.leases.spawn_at = self.lease_retry_at(
                        run,
                        &error,
                        run.stored.process_heartbeat_seconds,
                        signal,
                    );
                    run.last_failure = Some(error);
                    return Ok(LeaseStep::Continue);
                }
            };
            self.record_answer(run, &check).await?;

            if check.valid {
                run.leases.spawned = true;
                self.mark_process_alive(run, &check, sent_at);
                return Ok(LeaseStep::Continue);
            }
            if check.reason == Some(LicenseReason::ProcessTrackingNotEnabled) {
                return Ok(LeaseStep::Continue);
            }
            // A second lost lease right after a claim is a refusal, or both requests could repeat without an end.
            if has_claimed || !lost_its_lease(&check) {
                return self.refuse_lease(run, check).await;
            }

            let step = self.claim_again(run, signal).await?;
            if step != LeaseStep::Continue {
                return Ok(step);
            }
            has_claimed = true;
        }
    }

    async fn claim_again(
        &mut self,
        run: &mut Run,
        signal: &CallSignal,
    ) -> Result<LeaseStep, Error> {
        let sent_at = self.clock.uptime();
        let check = match signal.send(self.client.claim(run.claim_request())).await {
            Ok(check) => check,
            Err(error) => {
                run.leases.heartbeat_at =
                    self.lease_retry_at(run, &error, run.stored.heartbeat_seconds, signal);
                run.last_failure = Some(error);
                // The processes of the device ended with the old binding. A process request before the next claim
                // would only cause another claim.
                run.leases.spawned = false;
                run.leases.spawn_at = run.leases.heartbeat_at;
                return Ok(LeaseStep::ClaimFailed);
            }
        };
        self.record_answer(run, &check).await?;
        if !check.valid {
            return self.refuse_lease(run, check).await;
        }

        self.mark_claimed(run, &check, sent_at);
        run.confirmed = Some(self.license_from_check(&run.stored, &check)?);

        Ok(LeaseStep::Continue)
    }

    // A claim starts the device lease. The processes of the device ended with the old binding.
    fn mark_claimed(&self, run: &mut Run, check: &LicenseCheck, sent_at: Duration) {
        run.leases = Leases::default();
        if check
            .heartbeat
            .as_ref()
            .is_some_and(|heartbeat| heartbeat.required)
        {
            self.mark_device_alive(run, check, sent_at);
        }
    }

    // The lease starts when Seatify receives the request. The time of sending is earlier, so the lease of the manager
    // never ends after the lease on the server.
    fn mark_device_alive(&self, run: &mut Run, check: &LicenseCheck, sent_at: Duration) {
        if let Some(settings) = &check.heartbeat {
            let interval = settings.interval.unwrap_or_default();
            run.leases.heartbeat_at = self.beat_time(interval);
            run.leases.device_ends_at = sent_at + interval + settings.grace.unwrap_or_default();
        }
    }

    fn mark_process_alive(&self, run: &mut Run, check: &LicenseCheck, sent_at: Duration) {
        if let Some(settings) = &check.process_heartbeat {
            let interval = settings.interval.unwrap_or_default();
            run.leases.process_heartbeat_at = self.beat_time(interval);
            run.leases.process_ends_at = sent_at + interval + settings.grace.unwrap_or_default();
        }
    }

    // Without a grace period, a lease ends exactly one interval after the heartbeat. Each heartbeat is due a tenth of
    // the interval early, but at most one minute early, so it arrives in time.
    fn beat_time(&self, interval: Duration) -> Duration {
        self.clock.uptime() + interval - (interval / 10).min(Duration::from_secs(60))
    }

    fn is_due(&self, uptime: Duration) -> bool {
        self.clock.uptime() + DUE_TOLERANCE >= uptime
    }

    // The clock of the device can be set back while the application runs. A clock that the user cannot set measures
    // the time since the anchor, so the time of the manager does not move back with the clock of the device.
    fn now(&self) -> OffsetDateTime {
        let passed = self.clock.uptime().saturating_sub(self.anchor.uptime);
        let passed = time::Duration::try_from(passed).unwrap_or(time::Duration::MAX);

        self.clock
            .now()
            .max(self.anchor.date.saturating_add(passed))
    }

    // The signed date of an answer is the real time. It can be earlier than the time of the manager when the clock of
    // the device was set forward.
    fn anchor_time(&mut self, signed_at: OffsetDateTime) {
        self.anchor = TimeAnchor {
            date: signed_at,
            uptime: self.clock.uptime(),
        };
    }

    // The latest seen time also moves back to the signed date. A clock that was set far forward by mistake would
    // otherwise leave a latest seen time in the future, and every later start without a network would refuse the
    // license file.
    fn trust(&mut self, run: &mut Run, signed_at: OffsetDateTime) {
        self.anchor_time(signed_at);
        run.stored.latest_seen_at = signed_at;
    }

    async fn record_answer(&mut self, run: &mut Run, check: &LicenseCheck) -> Result<(), Error> {
        self.trust(run, check.signed_at);
        run.last_failure = None;
        if run.stored.apply_settings(check) {
            // The stored license file still has the old settings. A validation replaces the file.
            run.refresh = Refresh::NOW;
            self.persist(run).await?;
        }

        Ok(())
    }

    // Each run moves the latest seen time forward by its length. A clock that is set to the same date before each
    // start then cannot keep a license file valid. Only the time is written, because another copy of the application
    // can have stored a newer license file or a refusal since the last save.
    async fn store_time(&self, run: &mut Run) -> Result<(), Error> {
        run.stored.latest_seen_at = run.stored.latest_seen_at.max(self.now());

        match self.store.load().await? {
            Some(mut current)
                if current.license_key == run.stored.license_key
                    && current.latest_seen_at < run.stored.latest_seen_at =>
            {
                current.latest_seen_at = run.stored.latest_seen_at;
                self.store.save(&current).await
            }
            _ => Ok(()),
        }
    }

    // Another copy of the application can release or replace the license while this copy runs. A save would then
    // bring the old license back. No lock covers the read and the save, so two copies that write in the same moment
    // can still replace the value of each other.
    async fn persist(&self, run: &Run) -> Result<(), Error> {
        let result = match self.store.load().await {
            Ok(Some(current)) if current.license_key == run.stored.license_key => {
                self.store.save(&run.stored).await
            }
            Ok(_) => Ok(()),
            Err(error) => Err(error),
        };
        if let Err(error) = &result {
            self.shown
                .set_state(LicenseState::StorageUnavailable(error.clone()));
        }

        result
    }

    // Every refusal removes the license file, so a reason that this version of the SDK does not know cannot leave a
    // file that grants access at the next start. A process limit refuses only this copy of the application and not
    // the license.
    async fn refuse(
        &mut self,
        run: &mut Run,
        reason: LicenseReason,
        check: Option<&LicenseCheck>,
    ) -> Result<(), Error> {
        run.waits_for_lease = false;
        if reason == LicenseReason::ProcessLimitReached {
            run.leases.spawn_at = self.clock.uptime().saturating_add(self.retry_interval);
            self.persist(run).await?;
            self.shown.set_state(refusal_state(reason, None, false));
            return Ok(());
        }

        run.stored.license_file = None;
        let mut license = check.and_then(|check| self.license_from_check(&run.stored, check).ok());
        // A trial always expires at its expiry date, so the confirmed license shows how the trial ended.
        if license.is_none() && reason == LicenseReason::Expired && run.stored.trial {
            license = run.confirmed.clone().map(|confirmed| ManagedLicense {
                license_file_expires_at: None,
                ..ended_trial(confirmed)
            });
        }

        run.stored.refusal = Some(StoredRefusal {
            reason: reason.clone(),
            license: license.clone().map(Into::into),
        });
        self.persist(run).await?;
        self.shown
            .set_state(refusal_state(reason, license, run.stored.trial));

        Ok(())
    }

    async fn refuse_lease(
        &mut self,
        run: &mut Run,
        check: LicenseCheck,
    ) -> Result<LeaseStep, Error> {
        let reason = check.reason.clone().ok_or(Error::UnreadableAnswer)?;
        self.refuse(run, reason, Some(&check)).await?;

        Ok(LeaseStep::Refused)
    }

    async fn check_stored_file(&self, run: &mut Run) -> StoredFile {
        let Some(license_file) = &run.stored.license_file else {
            return StoredFile::Missing;
        };
        if self.algorithm.is_none() {
            return StoredFile::Missing;
        }

        let result = self
            .open(license_file, &run.stored.license_key)
            .and_then(|contents| {
                let check = contents.check_at(self.now(), Some(run.stored.latest_seen_at))?;
                Ok((contents, check))
            });
        match result {
            Ok((contents, check)) => {
                run.stored.latest_seen_at = check.latest_seen_at;
                run.stored.apply_file_settings(&contents);
                StoredFile::Checked {
                    license: Box::new(license_from_file(&run.stored, contents, &check)),
                    check,
                }
            }
            Err(Error::InvalidLicenseFile) => {
                // A damaged file never passes the checks again. Only a new check-out replaces it.
                run.stored.license_file = None;
                let _ = self.persist(run).await;
                StoredFile::Missing
            }
            Err(error) => StoredFile::Unusable(error),
        }
    }

    fn open(&self, license_file: &str, license_key: &str) -> Result<LicenseFileContents, Error> {
        open(
            license_file,
            license_key,
            self.algorithm.ok_or(Error::InvalidLicenseFile)?,
            &self.client.api.verifier.signing_keys,
            &*self.client.device,
        )
    }

    fn license_from_check(
        &self,
        stored: &StoredLicense,
        check: &LicenseCheck,
    ) -> Result<ManagedLicense, Error> {
        let (Some(license), Some(limits), Some(status)) =
            (&check.license, &check.limits, &check.status)
        else {
            return Err(Error::UnreadableAnswer);
        };
        let file = stored
            .license_file
            .as_ref()
            .and_then(|license_file| self.open(license_file, &stored.license_key).ok());

        Ok(ManagedLicense {
            license_key: stored.license_key.clone(),
            user: stored.user.clone(),
            id: license.id.clone(),
            name: license.name.clone(),
            status: status.clone(),
            expired: check.expired,
            expires_at: license.expires_at,
            entitlements: check.entitlements.clone(),
            limits: limits.clone(),
            verified_at: check.signed_at,
            license_file_expires_at: file.map(|contents| contents.meta.expires_at),
        })
    }
}

fn license_from_file(
    stored: &StoredLicense,
    contents: LicenseFileContents,
    check: &LicenseFileCheck,
) -> ManagedLicense {
    ManagedLicense {
        license_key: stored.license_key.clone(),
        user: stored.user.clone(),
        id: contents.license.id,
        name: contents.license.name,
        status: check.status.clone(),
        expired: check.expired,
        expires_at: contents.license.expires_at,
        entitlements: contents.entitlements,
        limits: contents.limits,
        verified_at: contents.meta.issued_at,
        license_file_expires_at: Some(contents.meta.expires_at),
    }
}

fn refusal_state(
    reason: LicenseReason,
    license: Option<ManagedLicense>,
    is_trial: bool,
) -> LicenseState {
    match license {
        Some(license) if is_trial && reason == LicenseReason::Expired => {
            LicenseState::TrialEnded(license)
        }
        license => LicenseState::Refused { reason, license },
    }
}

fn refusal_error(reason: Option<LicenseReason>) -> Error {
    reason.map_or(Error::UnreadableAnswer, |reason| Error::LicenseRefused {
        reason,
    })
}

fn lost_its_lease(check: &LicenseCheck) -> bool {
    check.reason == Some(LicenseReason::NotClaimed)
        && check
            .heartbeat
            .as_ref()
            .is_some_and(|heartbeat| heartbeat.required)
}

fn normalized_license_key(license_key: &str) -> String {
    license_key.trim().to_uppercase()
}
