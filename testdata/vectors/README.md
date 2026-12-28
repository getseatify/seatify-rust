# Shared test data of the Seatify SDKs

Every Seatify SDK tests itself with these files. They prove that an SDK builds the same signing string as the API, opens the same license files and sends the same fingerprint as the other SDKs.

A new SDK copies this whole folder into its own tests. The copy must include `.gitattributes`, because Git can change the line endings on Windows, and the signatures and hashes then do not match.

All keys, IDs and license keys in this folder are test values. They do not work on `seatify.dev`.

| Folder | Content |
| --- | --- |
| `recorded/` | Answers that a local copy of the API gave |
| `answers/` | Signed answers, and answers that an SDK must refuse |
| `license-files/` | License files, and license files that an SDK must refuse |
| `fingerprints/` | Hardware IDs and their fingerprints |

Each file is one case. A test reads all files of a folder, so a new file needs no new test. The files in `recorded/` are the exception. Each of them needs a test that knows its endpoint.

The names of the errors, such as `invalidSignature`, are the same for all SDKs. Each SDK writes them in the style of its language. A field `error` that is `null` means that the case succeeds.

## `recorded/`

The name of a file has the endpoint, the status and the result, such as `spawn-200-process-limit-reached.json`.

| Field | Description |
| --- | --- |
| `request.method`, `request.url` | The request that the SDK must send. The base URL is the part of the URL before the path. |
| `request.publishable_key` | The value of `Seatify-Publishable-Key`. Requests to the Distribution API do not have it. |
| `request.license_key` | The value of `Seatify-License-Key`. Only requests to the Distribution API have it. |
| `request.signing_key_id` | The value of `Seatify-Signing-Key` |
| `request.nonce` | The value of `Seatify-Nonce`. The test makes the SDK use this nonce. |
| `request.body` | The JSON body that the SDK must send, or `null`. The order of the fields is not important. |
| `signing_public_key` | The public key of `request.signing_key_id`, in Base64 |
| `response.status` | The status of the answer |
| `response.headers` | The headers of the answer, with names in lower case |
| `response.body` | The exact body of the answer as a string. The digest is over its UTF-8 bytes. |

- An answer with the status 200 has a valid signature. The other answers have no signature.
- `update-200-artifact.bin` is the downloaded file of `update-200.json`.
- `ping-400-unknown-signing-key.json` names a key ID that does not exist, so its public key does not belong to that ID.
- `claim-200.json` and `start-trial-200.json` were recorded when the API named the license user `customer`. The requests in these files have the current name `user`. The signature does not cover the body of the request, so both answers still verify.

## `answers/`

Every case is the answer to one `ping` request.

| Field | Description |
| --- | --- |
| `description` | The reason for the case |
| `request` | The same fields as in `recorded/` |
| `signing_keys` | The embedded keys of the application. Each key ID has a public key in Base64. |
| `response` | The same fields as in `recorded/` |
| `expected.error` | `invalidSignature`, or `null` |
| `expected.signed_at` | The signed date that the result must have, or `null` when the case is refused |

The SDK must not compare the signed date with the clock in these cases.

## `license-files/`

| Field | Description |
| --- | --- |
| `description` | The reason for the case |
| `license_file` | The text of the license file |
| `license_key` | The license key that the application passes |
| `signing_keys` | The embedded keys of the application. Each key ID has a public key in Base64. |
| `algorithm` | The algorithm that the application expects, `plain` or `encrypted` |
| `fingerprint` | The fingerprint of the device. When it is `null`, reading the fingerprint must fail with `fingerprintUnavailable`. |
| `expected.error` | `invalidLicenseFile`, `invalidSigningKey`, `fingerprintUnavailable`, or `null` |
| `expected.contents` | The contents of the opened file, or `null` when the case is refused |

- A file for the whole license must open when `fingerprint` is `null`. This proves that the SDK reads the device only for a file that belongs to one device.
- These cases open a file and do not check it at a time. Most of the files have expired or will expire, so a test must not compare them with the current time.
- Only the files `*-processes-tracked.json` and `*-processes-not-tracked.json` have the field `process_heartbeat`. The other files show the format of older files. An SDK must open them and must keep the difference between a missing field and a field with `tracked: false`.
- The two files `worked-example-*.json` were signed by another program. They have no field `trial`, and an SDK must read a missing field as `false`.

## `fingerprints/`

| Field | Description |
| --- | --- |
| `description` | The reason for the case |
| `platform` | `darwin`, `windows` or `linux` |
| `hardware_id` | The value exactly as the platform returns it. For Linux, it is the content of `/etc/machine-id`. |
| `expected.error` | `fingerprintUnavailable`, or `null` |
| `expected.fingerprint` | The fingerprint that the SDK must send, or `null` when there is no hardware ID |

A test passes `hardware_id` to the part of the SDK that makes the fingerprint. It can therefore run the cases of all platforms on one platform.
