import { activate, onStateChange, release, SeatifyError, startTrial } from "@seatify/tauri";
import { invoke } from "@tauri-apps/api/core";

const activation = element("activation");
const trialButton = element("trial");
const releaseButton = element("release");
const message = element("message");

onStateChange((state) => {
  element("state").textContent = describe(state);
  activation.hidden = state.grantsAccess;
  trialButton.hidden = state.type !== "unlicensed";
  releaseButton.hidden = !state.grantsAccess;
});

activation.addEventListener("submit", (event) => {
  event.preventDefault();
  const input = /** @type {HTMLInputElement} */ (element("license-key"));
  show(activate({ licenseKey: input.value }));
});
trialButton.addEventListener("click", () => show(startTrial()));
releaseButton.addEventListener("click", () => show(release()));
element("export").addEventListener("click", () => show(invoke("export")));

/** @param {Promise<unknown>} result */
async function show(result) {
  try {
    const text = await result;
    message.textContent = typeof text === "string" ? text : "";
  } catch (error) {
    message.textContent = explain(error);
  }
}

/** @param {unknown} error */
function explain(error) {
  if (!(error instanceof SeatifyError)) {
    return String(error);
  }
  if (error.code === "network") {
    return "Seatify cannot be reached. Check the internet connection.";
  }
  return `The action failed: ${error.reason ?? error.message}`;
}

/** @param {import("@seatify/tauri").LicenseState} state */
function describe(state) {
  switch (state.type) {
    case "loading":
      return "The license is loading.";
    case "licensed":
      return "The license is active.";
    case "trial":
      return `The trial ends on ${state.license.expiresAt?.toLocaleString()}.`;
    case "trialEnded":
      return "The trial has ended.";
    case "refused":
      return `The license cannot be used: ${state.reason}`;
    case "unverified":
      return "Connect to the internet to check the license.";
    case "storageUnavailable":
      return "The stored license cannot be read.";
    default:
      return "This device has no license.";
  }
}

/** @param {string} id */
function element(id) {
  return /** @type {HTMLElement} */ (document.getElementById(id));
}
