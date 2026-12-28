import type { LicenseReason } from "./license-state.ts";

/**
 * The cause of a {@link SeatifyError}. A later version of the plugin can add a code.
 *
 * - `licenseRefused`: Seatify refused an activation, a trial start or a release. The error has the `reason`.
 * - `licenseAlreadyStored`: The app already stores a license that is not a trial.
 * - `network`: The request did not reach the API, or the answer did not arrive.
 * - `invalidSignature`: The answer has no valid signature. Handle it as if the API could not be reached.
 * - `rateLimited`: The app sent too many requests. The error has `retryAfterMs`.
 * - `unexpectedStatus`: The API answered with a status that the plugin does not expect, such as 500.
 * - `unreadableAnswer`: The signature is valid, but the body is not the JSON that the plugin expects.
 * - `invalidRequest`: The API answered with the status 400, such as for a user reference that is too long.
 * - `invalidPublishableKey`: The publishable key is missing, deleted or not valid.
 * - `fingerprintUnavailable`: The hardware ID of the device cannot be read.
 * - `invalidLicenseFile`: The policy uses another algorithm than the plugin, or the license file is damaged.
 * - `licenseFileExpired`: The lifetime of the license file has ended. Ask the user to connect to the internet.
 * - `clockMovedBack`: The clock of the device is earlier than a time that the app has already seen.
 * - `storageUnavailable`: The stored license cannot be read, written or deleted.
 */
export type SeatifyErrorCode =
  | "licenseRefused"
  | "licenseAlreadyStored"
  | "network"
  | "invalidSignature"
  | "rateLimited"
  | "unexpectedStatus"
  | "unreadableAnswer"
  | "invalidRequest"
  | "invalidPublishableKey"
  | "fingerprintUnavailable"
  | "invalidLicenseFile"
  | "licenseFileExpired"
  | "clockMovedBack"
  | "storageUnavailable"
  // The empty intersection keeps the known values in the suggestions of an editor.
  | (string & {});

/** An error as the plugin sends it. */
export interface ErrorPayload {
  code: string;
  message: string;
  reason?: LicenseReason;
  retryAfterMs?: number;
}

/**
 * An error of the license. Test `code` to find the cause. The message is written for developers, such as for a log.
 * Show the users of the app your own message for each code.
 */
export class SeatifyError extends Error {
  override readonly name: string = "SeatifyError";
  readonly code: SeatifyErrorCode;

  /** The reason of the refusal. Only an error with the code `licenseRefused` has it. */
  readonly reason: LicenseReason | undefined;

  /** The time to wait in milliseconds. Only an error with the code `rateLimited` has it. */
  readonly retryAfterMs: number | undefined;

  constructor({ code, message, reason, retryAfterMs }: ErrorPayload) {
    super(message);
    this.code = code;
    this.reason = reason;
    this.retryAfterMs = retryAfterMs;
  }
}
