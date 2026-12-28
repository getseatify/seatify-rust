use std::{
    pin::pin,
    sync::Arc,
    task::{Context, Waker},
    time::Duration,
};

use tokio::{sync::Mutex, task::AbortHandle};

use crate::clock::Clock;

use super::session::{DUE_TOLERANCE, Session};

// The timers of Tokio can stop while the device sleeps, and Rust gives no notice when the device wakes. A short timer
// finds the work that became due in that time.
const WAKE_CHECK_INTERVAL: Duration = Duration::from_secs(60);

/// The task that waits for the next work of the schedule. It ends when this value is dropped.
pub(super) struct BackgroundTask(AbortHandle);

impl Drop for BackgroundTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Plans the next work after a call. Only the call that has its turn plans the work, because each call can change the
/// times. The task of an earlier plan is then still waiting, so its end never stops work that already runs.
pub(super) fn plan_work(sessions: &Arc<Mutex<Session>>, session: &mut Session) {
    session.background_task = None;
    let Some((delay, signal)) = session.next_work() else {
        return;
    };

    let clock = session.clock();
    let mut work_at = clock.uptime().saturating_add(delay);
    let mut next_turn = None;
    if delay.is_zero() {
        // A lock gets its place in the queue with its first poll. The work needs its place now, so a stop right after a
        // start waits for the validation.
        let mut turn = Box::pin(sessions.clone().lock_owned());
        let _ = pin!(&mut turn).poll(&mut Context::from_waker(Waker::noop()));
        next_turn = Some(turn);
    }

    // The task must not keep a manager alive that the application has dropped.
    let sessions = Arc::downgrade(sessions);
    let task = tokio::spawn(async move {
        loop {
            let turn = match next_turn.take() {
                Some(turn) => turn,
                None => {
                    wait_until(&*clock, work_at).await;
                    let Some(sessions) = sessions.upgrade() else {
                        return;
                    };
                    Box::pin(sessions.lock_owned())
                }
            };

            let mut session = turn.await;
            if signal.was_stopped() {
                return;
            }
            session.run_scheduled_work(&signal).await;
            let Some((delay, _)) = session.next_work() else {
                return;
            };
            work_at = clock.uptime().saturating_add(delay.max(DUE_TOLERANCE));
        }
    });
    session.background_task = Some(BackgroundTask(task.abort_handle()));
}

async fn wait_until(clock: &dyn Clock, uptime: Duration) {
    loop {
        let remaining = uptime.saturating_sub(clock.uptime());
        if remaining.is_zero() {
            return;
        }
        tokio::time::sleep(remaining.min(WAKE_CHECK_INTERVAL)).await;
    }
}
