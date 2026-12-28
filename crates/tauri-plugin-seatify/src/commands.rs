use std::collections::BTreeMap;

use seatify::{ActivateRequest, ManagedTrialRequest};
use tauri::{AppHandle, Runtime, State, Webview, command, ipc::Channel};

use crate::{
    SeatifyExt,
    subscriptions::Subscriptions,
    window_error::WindowError,
    window_state::{WindowState, WindowStoredLicense, WindowUser},
};

#[command]
pub fn get_state<R: Runtime>(app: AppHandle<R>) -> WindowState {
    (&app.seatify().state()).into()
}

#[command]
pub fn subscribe<R: Runtime>(
    webview: Webview<R>,
    subscriptions: State<'_, Subscriptions>,
    channel: Channel<WindowState>,
) -> tauri::Result<()> {
    subscriptions.add(&webview, channel)
}

#[command]
pub fn unsubscribe<R: Runtime>(
    webview: Webview<R>,
    subscriptions: State<'_, Subscriptions>,
    channel_id: u32,
) {
    subscriptions.remove(webview.label(), channel_id);
}

#[command]
pub async fn notify_network_available<R: Runtime>(app: AppHandle<R>) {
    app.seatify().notify_network_available().await;
}

#[command]
pub async fn activate<R: Runtime>(
    app: AppHandle<R>,
    license_key: String,
    user: Option<WindowUser>,
) -> Result<(), WindowError> {
    let mut request = ActivateRequest::new(license_key);
    request.user = user.map(Into::into);

    Ok(app.seatify().activate(request).await?)
}

#[command]
pub async fn start_trial<R: Runtime>(
    app: AppHandle<R>,
    user: Option<WindowUser>,
) -> Result<(), WindowError> {
    let mut request = ManagedTrialRequest::new();
    request.user = user.map(Into::into);

    Ok(app.seatify().start_trial(request).await?)
}

#[command]
pub async fn refresh<R: Runtime>(app: AppHandle<R>) -> Result<(), WindowError> {
    Ok(app.seatify().refresh().await?)
}

#[command]
pub async fn release<R: Runtime>(app: AppHandle<R>) -> Result<(), WindowError> {
    Ok(app.seatify().release().await?)
}

#[command]
pub fn stored_license<R: Runtime>(app: AppHandle<R>) -> Option<WindowStoredLicense> {
    let manager = app.seatify();

    manager
        .stored_license_key()
        .map(|license_key| WindowStoredLicense {
            license_key,
            user: manager.stored_user().map(Into::into),
        })
}

#[command]
pub fn update_headers<R: Runtime>(app: AppHandle<R>) -> BTreeMap<String, String> {
    app.seatify()
        .update_headers()
        .iter()
        .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())))
        .collect()
}
