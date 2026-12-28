use std::{
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

use seatify::LicenseManager;
use tauri::Resource;
use tokio::{
    runtime::{Handle, RuntimeFlavor},
    task::block_in_place,
};

// The user waits for the app to end, and a network that does not answer must not hold it longer.
const EXIT_TIMEOUT: Duration = Duration::from_secs(2);

/// Stops the manager when it is dropped.
///
/// Tauri drops the resources of the app at each exit. The event `RunEvent::Exit` is not enough, because it is missing
/// when the main thread restarts the app and when `tauri-plugin-updater` runs an installer on Windows.
pub struct StopOnExit(pub Arc<LicenseManager>);

impl Resource for StopOnExit {}

impl Drop for StopOnExit {
    fn drop(&mut self) {
        let manager = self.0.clone();
        let (stopped, wait) = mpsc::channel();

        // The exit can run on a thread of the async runtime, and such a thread cannot block on a future.
        thread::spawn(move || {
            tauri::async_runtime::block_on(manager.stop());
            let _ = stopped.send(());
        });
        let wait_for_stop = || {
            let _ = wait.recv_timeout(EXIT_TIMEOUT);
        };

        // The stop needs a free worker of the runtime, and this thread can be the last one.
        match Handle::try_current().map(|runtime| runtime.runtime_flavor()) {
            Ok(RuntimeFlavor::MultiThread) => block_in_place(wait_for_stop),
            _ => wait_for_stop(),
        }
    }
}
