import type { SeatifyError } from "./errors.ts";

/**
 * The state of the license of the app.
 *
 * Decide on `grantsAccess`. Use `type` to choose the window or the message for the user. A later version of the
 * plugin can add a type, so handle a type that you do not know like `unlicensed`.
 *
 * - `loading`: The plugin has not finished its start yet.
 * - `unlicensed`: No license is stored. Ask the user for a license key and call `activate`, or call `startTrial`.
 * - `licensed`: The License API or a valid license file confirmed the license.
 * - `trial`: The License API or a valid license file confirmed a trial that still runs. The `expiresAt` of the
 *   license is the end of the trial.
 * - `trialEnded`: The trial has ended. The license key stays stored. Ask the user to buy a license, and call
 *   `activate` with the paid license key.
 * - `refused`: The License API refused the stored license, or the stored license file shows an expired license. The
 *   license key stays stored. The reason `process_limit_reached` means that the device already runs as many copies
 *   of the app as the policy allows. Ask the user to close another copy, and call `refresh`.
 * - `unverified`: A license is stored, but neither the License API nor a license file confirmed it. Ask the user to
 *   connect to the internet, and call `refresh`. Under a policy that requires heartbeats or counts concurrent runs,
 *   the state is also `unverified` when the License API has not confirmed this run, even with a valid license file.
 * - `storageUnavailable`: The stored license cannot be read or written. When the stored license is damaged,
 *   `activate` replaces it.
 */
export type LicenseState =
  | { type: "loading"; grantsAccess: false }
  | { type: "unlicensed"; grantsAccess: false }
  | { type: "licensed"; grantsAccess: true; license: ManagedLicense }
  | { type: "trial"; grantsAccess: true; license: ManagedLicense }
  | { type: "trialEnded"; grantsAccess: false; license: ManagedLicense }
  | {
      type: "refused";
      grantsAccess: false;
      reason: LicenseReason;

      /** It is `null` when the refusal has no license, such as after `license_not_found`. */
      license: ManagedLicense | null;
    }
  | { type: "unverified"; grantsAccess: false; error: SeatifyError }
  | { type: "storageUnavailable"; grantsAccess: false; error: SeatifyError };

/** The license of the app. It never has the license key or the user. Call `storedLicense` to get them. */
export interface ManagedLicense {
  id: string;
  name: string | null;
  status: LicenseStatus;

  /**
   * It is `true` when the expiry date and the grace period have passed. An expired license still grants access when
   * the policy uses Keep access or Perpetual fallback.
   */
  expired: boolean;

  /** The expiry date. It is `null` when the license does not expire. */
  expiresAt: Date | null;

  entitlements: Entitlement[];
  limits: Limits;

  /**
   * The time when Seatify last confirmed the license. This is the signed date of the last answer, or the issue time
   * of the license file when the License API could not be reached.
   */
  verifiedAt: Date;

  /** The time until which the license works without the License API. It is `null` when no license file is stored. */
  licenseFileExpiresAt: Date | null;
}

export interface Entitlement {
  /** The code of the entitlement. Check this value in the app. */
  code: string;
  name: string;
}

/** The limits of a license. The value `null` means that there is no limit. */
export interface Limits {
  maxDevices: number | null;
  maxSeats: number | null;

  /** The limit on concurrent runs on each device. */
  maxProcesses: number | null;
}

/** The person who uses a license. An activation needs the user when the policy binds users. */
export interface LicenseUser {
  /**
   * The user ID from your own system. Use the same value every time. The License API compares the reference as an
   * exact string, and it accepts up to 191 characters.
   */
  externalRef: string;
  email?: string | undefined;
  firstName?: string | undefined;
  lastName?: string | undefined;
}

/**
 * The state of a license. Seatify can add a status, and the value is then the text of the API.
 *
 * - `active`: The license can be used, and its expiry date has not passed.
 * - `grace`: The expiry date has passed, but the grace period has not ended.
 * - `expired`: The expiry date and the grace period have passed.
 * - `suspended`: The vendor suspended the license.
 */
export type LicenseStatus =
  | "active"
  | "grace"
  | "expired"
  | "suspended"
  // The empty intersection keeps the known values in the suggestions of an editor.
  | (string & {});

/**
 * The cause of a refusal. Seatify can add a reason, and the value is then the text of the API.
 *
 * - `license_not_found`: No license has this key. Ask the user to check the key.
 * - `product_mismatch`: The license belongs to another product. Ask the user to check the key.
 * - `suspended`: The license is suspended.
 * - `expired`: The license has expired, and the policy uses Expire.
 * - `device_required`: The policy binds devices, and the request has no device.
 * - `customer_required`: The policy binds users, and the activation has no user.
 * - `device_limit_reached`: All device slots of the license are taken. The user must release another device first.
 * - `seat_limit_reached`: All seats of the license are taken.
 * - `not_claimed`: This device was released, such as from the dashboard. Activate the stored license again.
 * - `process_limit_reached`: All process slots of the device are taken.
 * - `trial_not_enabled`: The product has no trial, or new trials are not allowed and the device has no trial.
 * - `trial_limit_reached`: The vendor has reached the trial limit of its plan, and the device has no trial.
 */
export type LicenseReason =
  | "license_not_found"
  | "product_mismatch"
  | "suspended"
  | "expired"
  | "device_required"
  | "customer_required"
  | "device_limit_reached"
  | "seat_limit_reached"
  | "not_claimed"
  | "process_limit_reached"
  | "trial_not_enabled"
  | "trial_limit_reached"
  | (string & {});
