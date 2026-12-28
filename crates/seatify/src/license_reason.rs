use crate::open_enum::open_enum;

open_enum! {
    /// The cause of a refused answer. A refused answer is a result and not an error.
    LicenseReason {
        /// No license has this key. Ask the user to check the key.
        LicenseNotFound = "license_not_found",

        /// The license belongs to another product than the publishable key. Ask the user to check the key.
        ProductMismatch = "product_mismatch",

        /// The license is suspended.
        Suspended = "suspended",

        /// The license has expired, and the policy uses Expire.
        Expired = "expired",

        /// The policy binds devices, and the request has no device.
        DeviceRequired = "device_required",

        /// The policy binds users, and the claim has no user.
        CustomerRequired = "customer_required",

        /// All device slots of the license are taken. The user must release another device first.
        DeviceLimitReached = "device_limit_reached",

        /// All seats of the license are taken.
        SeatLimitReached = "seat_limit_reached",

        /// The device has no binding on this license, or its heartbeat lease has ended. Claim the license
        /// again.
        NotClaimed = "not_claimed",

        /// The policy does not require heartbeats. Stop sending them.
        HeartbeatNotRequired = "heartbeat_not_required",

        /// The policy does not allow offline validation.
        OfflineValidationNotEnabled = "offline_validation_not_enabled",

        /// The policy does not count concurrent runs.
        ProcessTrackingNotEnabled = "process_tracking_not_enabled",

        /// All process slots of the device are taken.
        ProcessLimitReached = "process_limit_reached",

        /// The device has no running process with this process ID.
        ProcessNotSpawned = "process_not_spawned",

        /// The product has no trial, or new trials are not allowed and the device has no trial.
        TrialNotEnabled = "trial_not_enabled",

        /// The vendor has reached the trial limit of its plan, and the device has no trial.
        TrialLimitReached = "trial_limit_reached",

        /// The license is a trial license. The device of a trial license cannot be released.
        ReleaseNotAllowed = "release_not_allowed",
    }
}
