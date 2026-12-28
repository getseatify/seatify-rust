use std::sync::{Mutex, MutexGuard, PoisonError};

use seatify::LicenseState;
use tauri::{Runtime, Webview, ipc::Channel};

use crate::window_state::WindowState;

/// The pages that follow the state.
///
/// A channel gives the state only to a page that has the permission. An event of Tauri would also reach the other
/// windows, and every window could send a false one.
#[derive(Default)]
pub struct Subscriptions(Mutex<Values>);

struct Values {
    state: WindowState,
    subscriptions: Vec<Subscription>,
}

struct Subscription {
    webview: String,
    window: String,
    channel: Channel<WindowState>,
}

impl Default for Values {
    fn default() -> Self {
        Self {
            state: (&LicenseState::Loading).into(),
            subscriptions: Vec::new(),
        }
    }
}

impl Subscriptions {
    fn values(&self) -> MutexGuard<'_, Values> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn show(&self, state: &LicenseState) {
        let mut values = self.values();
        values.state = state.into();

        let Values {
            state,
            subscriptions,
        } = &mut *values;
        subscriptions.retain(|subscription| subscription.channel.send(state.clone()).is_ok());
    }

    // The lock covers both steps, so the page gets each state once and in order.
    pub fn add<R: Runtime>(
        &self,
        webview: &Webview<R>,
        channel: Channel<WindowState>,
    ) -> tauri::Result<()> {
        let mut values = self.values();
        channel.send(values.state.clone())?;
        values.subscriptions.push(Subscription {
            webview: webview.label().to_owned(),
            window: webview.window().label().to_owned(),
            channel,
        });

        Ok(())
    }

    pub fn remove(&self, webview: &str, channel_id: u32) {
        self.values().subscriptions.retain(|subscription| {
            subscription.webview != webview || subscription.channel.id() != channel_id
        });
    }

    pub fn remove_webview(&self, webview: &str) {
        self.values()
            .subscriptions
            .retain(|subscription| subscription.webview != webview);
    }

    pub fn remove_window(&self, window: &str) {
        self.values()
            .subscriptions
            .retain(|subscription| subscription.window != window);
    }
}
