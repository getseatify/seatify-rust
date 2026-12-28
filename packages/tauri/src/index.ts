import { Channel, invoke } from "@tauri-apps/api/core";
import { type ErrorPayload, SeatifyError } from "./errors.ts";
import type { LicenseState, LicenseUser } from "./license-state.ts";

export { SeatifyError, type SeatifyErrorCode } from "./errors.ts";
export type {
  Entitlement,
  LicenseReason,
  LicenseState,
  LicenseStatus,
  LicenseUser,
  Limits,
  ManagedLicense,
} from "./license-state.ts";

// JSON has no dates and no classes.
type InJson<Value> = Value extends Date
  ? string
  : Value extends SeatifyError
    ? ErrorPayload
    : Value extends object
      ? { [Field in keyof Value]: InJson<Value[Field]> }
      : Value;

type StatePayload = InJson<LicenseState>;

/** The request of {@link activate}. */
export interface ActivateRequest {
  /** The license key that the user entered. Spaces around the key and its case are ignored. */
  licenseKey: string;

  /** The person who uses the license. Set it when the policy binds users. */
  user?: LicenseUser | null | undefined;
}

/** The request of {@link startTrial}. */
export interface StartTrialRequest {
  /** The person who uses the trial. Seatify stores the user when the trial is created. */
  user?: LicenseUser | null | undefined;
}

/** The license key and the user of the stored license. */
export interface StoredLicense {
  licenseKey: string;
  user: LicenseUser | null;
}

/**
 * Returns the current state of the license.
 *
 * A user can change the code of a window. Check the license in Rust too, before a command does its work.
 */
export async function getState(): Promise<LicenseState> {
  return readState(await call<StatePayload>("get_state"));
}

/**
 * Calls the listener with the current state, and then with each new state. The returned function ends the
 * subscription.
 *
 * ```ts
 * const unsubscribe = await onStateChange((state) => {
 *   showLicenseWindow(!state.grantsAccess);
 * });
 * ```
 */
export async function onStateChange(
  listener: (state: LicenseState) => void,
): Promise<() => Promise<void>> {
  const channel = new Channel<StatePayload>((payload) => listener(readState(payload)));
  await call("subscribe", { channel });

  return () => call("unsubscribe", { channelId: channel.id });
}

/**
 * Activates a license key on this device. It needs the permission `seatify:allow-activate`.
 *
 * It throws a {@link SeatifyError}. The code is `licenseRefused` when Seatify refuses the license. After an error,
 * the state and the stored license do not change.
 */
export async function activate(request: ActivateRequest): Promise<void> {
  await call("activate", { ...request });
}

/**
 * Starts the trial of the product on this device. It needs the permission `seatify:allow-start-trial`.
 *
 * It throws a {@link SeatifyError}. After the code `network`, the plugin tries the start again in the background. The
 * code is `licenseAlreadyStored` when the stored license is not a trial.
 */
export async function startTrial(request?: StartTrialRequest): Promise<void> {
  await call("start_trial", { ...request });
}

/**
 * Validates the stored license. The plugin does this by itself, so call it when the user asks for it. It needs the
 * permission `seatify:allow-refresh`.
 *
 * A refusal is not an error, because the state has the reason. It throws a {@link SeatifyError} when Seatify cannot be
 * reached.
 */
export async function refresh(): Promise<void> {
  await call("refresh");
}

/**
 * Frees the device slot and removes the stored license. Call it when the user moves the license to another device. It
 * needs the permission `seatify:allow-release`.
 *
 * It throws a {@link SeatifyError}. After an error, the stored license stays.
 */
export async function release(): Promise<void> {
  await call("release");
}

/**
 * Returns the license key and the user of the stored license, or `null` when no license is stored. It needs the
 * permission `seatify:allow-stored-license`. Every script in the window can then read the license key.
 *
 * Use it to activate the license again after the reason `not_claimed`:
 *
 * ```ts
 * const license = await storedLicense();
 * if (license) {
 *   await activate(license);
 * }
 * ```
 */
export async function storedLicense(): Promise<StoredLicense | null> {
  return call("stored_license");
}

/**
 * Returns the headers that `@tauri-apps/plugin-updater` must send, so Seatify can check the license before it offers an
 * update. It needs the permission `seatify:allow-update-headers`, because the headers have the license key.
 *
 * ```ts
 * import { check } from "@tauri-apps/plugin-updater";
 *
 * const update = await check({ headers: await updateHeaders() });
 * ```
 *
 * Read the headers again before each check, because the license can change. The object is empty when no license is
 * stored.
 */
export async function updateHeaders(): Promise<Record<string, string>> {
  return call("update_headers");
}

async function call<Answer>(command: string, request?: Record<string, unknown>): Promise<Answer> {
  try {
    return await invoke<Answer>(`plugin:seatify|${command}`, request);
  } catch (error) {
    // Tauri itself rejects with a text, such as for a missing permission.
    throw isErrorPayload(error) ? new SeatifyError(error) : new Error(String(error));
  }
}

function isErrorPayload(error: unknown): error is ErrorPayload {
  return typeof error === "object" && error !== null && "code" in error;
}

function readState(payload: StatePayload): LicenseState {
  if ("error" in payload) {
    return { ...payload, error: new SeatifyError(payload.error) };
  }
  if (!("license" in payload) || !payload.license) {
    return payload as LicenseState;
  }

  const { license } = payload;
  return {
    ...payload,
    license: {
      ...license,
      expiresAt: readDate(license.expiresAt),
      verifiedAt: new Date(license.verifiedAt),
      licenseFileExpiresAt: readDate(license.licenseFileExpiresAt),
    },
  } as LicenseState;
}

function readDate(text: string | null): Date | null {
  return text === null ? null : new Date(text);
}
