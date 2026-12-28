use std::sync::{Mutex, MutexGuard, PoisonError};

use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::{Error, LicenseState, LicenseUser, StateUpdates, call_signal::CallGuard};

type ShownLicense = (String, Option<LicenseUser>);

/// The values that the application can read while a call runs.
pub(super) struct Shown(Mutex<Values>);

struct Values {
    state: LicenseState,
    last_error: Option<Error>,
    license: Option<ShownLicense>,
    listeners: Vec<UnboundedSender<LicenseState>>,
    background: Option<CallGuard>,
    trial_start_pending: bool,
}

impl Shown {
    pub(super) fn new() -> Self {
        Self(Mutex::new(Values {
            state: LicenseState::Loading,
            last_error: None,
            license: None,
            listeners: Vec::new(),
            background: None,
            trial_start_pending: false,
        }))
    }

    fn values(&self) -> MutexGuard<'_, Values> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn state(&self) -> LicenseState {
        self.values().state.clone()
    }

    pub(super) fn set_state(&self, state: LicenseState) {
        let mut values = self.values();
        // An error has no equality, so the text for developers shows whether the state is the same.
        let is_same = format!("{:?}", values.state) == format!("{state:?}");
        values.state = state.clone();
        if !is_same {
            values
                .listeners
                .retain(|listener| listener.send(state.clone()).is_ok());
        }
    }

    pub(super) fn updates(&self) -> StateUpdates {
        let (sender, receiver) = unbounded_channel();
        let mut values = self.values();
        let _ = sender.send(values.state.clone());
        values.listeners.push(sender);

        StateUpdates(receiver)
    }

    pub(super) fn last_error(&self) -> Option<Error> {
        self.values().last_error.clone()
    }

    pub(super) fn set_last_error(&self, error: Option<Error>) {
        self.values().last_error = error;
    }

    // The stored license cannot be read or written in this state, so the license in memory is not shown.
    pub(super) fn license(&self) -> Option<ShownLicense> {
        let values = self.values();

        match values.state {
            LicenseState::StorageUnavailable(_) => None,
            _ => values.license.clone(),
        }
    }

    pub(super) fn set_license(&self, license: Option<ShownLicense>) {
        self.values().license = license;
    }

    pub(super) fn trial_start_pending(&self) -> bool {
        self.values().trial_start_pending
    }

    pub(super) fn set_trial_start_pending(&self, is_pending: bool) {
        self.values().trial_start_pending = is_pending;
    }

    pub(super) fn begin_background(&self, guard: CallGuard) {
        self.values().background = Some(guard);
    }

    pub(super) fn end_background(&self) {
        self.values().background = None;
    }
}
