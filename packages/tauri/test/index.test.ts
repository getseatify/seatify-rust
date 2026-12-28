import type { Channel, InvokeArgs } from "@tauri-apps/api/core";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, expect, test, vi } from "vitest";
import {
  activate,
  getState,
  type LicenseState,
  onStateChange,
  release,
  SeatifyError,
  startTrial,
  storedLicense,
  updateHeaders,
} from "../src/index.ts";

const license = {
  id: "lic00000000000001",
  name: "ATLAS",
  status: "active",
  expired: false,
  expiresAt: "2027-06-01T00:00:00Z",
  entitlements: [{ code: "API_ACCESS", name: "API Access" }],
  limits: { maxDevices: 6, maxSeats: null, maxProcesses: 1 },
  verifiedAt: "2027-01-15T08:00:00Z",
  licenseFileExpiresAt: null,
};

vi.stubGlobal("window", globalThis);
afterEach(clearMocks);

function answer(handler: (args: any) => unknown): { command: string; args: InvokeArgs | undefined }[] {
  const calls: { command: string; args: InvokeArgs | undefined }[] = [];
  mockIPC((command, args) => {
    calls.push({ command, args });
    return handler(args);
  });
  return calls;
}

test("a state has dates", async () => {
  answer(() => ({ type: "licensed", grantsAccess: true, license }));

  expect(await getState()).toEqual({
    type: "licensed",
    grantsAccess: true,
    license: {
      ...license,
      expiresAt: new Date("2027-06-01T00:00:00Z"),
      verifiedAt: new Date("2027-01-15T08:00:00Z"),
      licenseFileExpiresAt: null,
    },
  });
});

test("a refusal without a license keeps its reason", async () => {
  const state = {
    type: "refused",
    grantsAccess: false,
    reason: "license_not_found",
    license: null,
  };
  answer(() => state);

  expect(await getState()).toEqual(state);
});

test("a state with an error has a SeatifyError", async () => {
  const error = { code: "network", message: "the API cannot be reached" };
  answer(() => ({ type: "unverified", grantsAccess: false, error }));

  const state = await getState();

  if (state.type !== "unverified") {
    throw new Error(`The type is ${state.type}.`);
  }
  expect(state.error).toBeInstanceOf(SeatifyError);
  expect(state.error).toMatchObject(error);
});

test("a listener gets each state until its subscription ends", async () => {
  let channel: Channel<unknown> | undefined;
  const calls = answer((args) => {
    channel ??= args.channel;
  });
  const states: LicenseState["type"][] = [];

  const unsubscribe = await onStateChange((state) => states.push(state.type));
  channel?.onmessage({ type: "loading", grantsAccess: false });
  channel?.onmessage({ type: "licensed", grantsAccess: true, license });
  await unsubscribe();

  expect(states).toEqual(["loading", "licensed"]);
  expect(calls.map(({ command }) => command)).toEqual([
    "plugin:seatify|subscribe",
    "plugin:seatify|unsubscribe",
  ]);
  expect(calls[1]?.args).toEqual({ channelId: channel?.id });
});

test("a refused activation throws the reason", async () => {
  const calls = answer(() =>
    Promise.reject({
      code: "licenseRefused",
      message: "the license was refused",
      reason: "device_limit_reached",
    }),
  );
  const request = { licenseKey: "ATLAS-1", user: { externalRef: "user-42" } };

  const error = await activate(request).catch((error: unknown) => error);

  expect(error).toBeInstanceOf(SeatifyError);
  expect(error).toMatchObject({ code: "licenseRefused", reason: "device_limit_reached" });
  expect(calls).toEqual([{ command: "plugin:seatify|activate", args: request }]);
});

test("a missing permission is not a SeatifyError", async () => {
  answer(() => Promise.reject("seatify.release not allowed"));

  const error = await release().catch((error: unknown) => error);

  expect(error).toBeInstanceOf(Error);
  expect(error).not.toBeInstanceOf(SeatifyError);
  expect(error).toMatchObject({ message: "seatify.release not allowed" });
});

test("the other functions call their commands", async () => {
  const calls = answer(() => null);

  await startTrial();
  await storedLicense();
  await updateHeaders();

  expect(calls.map(({ command }) => command)).toEqual([
    "plugin:seatify|start_trial",
    "plugin:seatify|stored_license",
    "plugin:seatify|update_headers",
  ]);
});
