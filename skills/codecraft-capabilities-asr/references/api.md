# CodeCraft File Transcription API v1

This reference covers complete WAV uploads on a workstation or other host that already holds a finished recording. For MCU/Linux live microphone recognition, implement the [realtime session and WebSocket protocol](realtime.md) instead of this HTTPS multipart endpoint. Do not automatically invoke both modes.

## Request and result

`POST /deviceapi/ai-services/v1/audio/transcriptions`

```http
POST /deviceapi/ai-services/v1/audio/transcriptions
Authorization: Device <Base64(eui + ":" + deviceKey)>
Content-Type: multipart/form-data; boundary=BOUNDARY

--BOUNDARY
Content-Disposition: form-data; name="file"; filename="audio.wav"
Content-Type: audio/wav

<complete WAV bytes>
--BOUNDARY
Content-Disposition: form-data; name="response_format"

json
--BOUNDARY--
```

Multipart fields: binary `file` and optional `response_format=json`. Before transmission, the script parses RIFF/fmt/data and validates the format, byte counts, and duration.

Returns `{text}` JSON. Empty text can mean no speech was recognized; do not resubmit automatically. ASR and STT name the same capability.

Accepts mono PCM 16-bit WAV at 8-48 kHz, up to 60 seconds and 10 MiB. MP3, stereo, floating-point WAV, or longer recordings cannot be sent directly. Preserve originals during explicitly requested conversion; do not silently truncate or split input into billable calls.

Each call costs 1000 quota units from the shared device balance.

## Fixed capability policy

Omit `model` and all provider, routing, endpoint, and thinking-mode overrides. The service selects one fixed implementation per capability and rejects unsupported request fields. No model discovery or client selection API is exposed. Responses expose documented capability fields without implementation metadata.

## Authentication and network

For first-time setup, follow [SenseCraft CLI onboarding](onboarding.md). For firmware or native Linux applications, read [device integration](device-integration.md); the Python configuration below is for optional workstation helpers.

Obtain `CODECRAFT_API_ORIGIN` through [origin lookup](onboarding.md#obtain-the-api-origin). Production is `https://api-gateway.seeed.cc`; test is `https://test-api-gateway.seeed.cc`. Export that value before calling a helper. The helpers do not discover or default a host. Plain HTTP is accepted only for an explicitly configured loopback fixture. Do not include `/deviceapi`, user information, a query, a fragment or another non-root path. Configure the actual origin before any Device API request.

After creating `CODECRAFT_WORKDIR` as shown in SKILL.md, point the client to a private credential file:

```sh
export CODECRAFT_DEVICE_FILE="$CODECRAFT_WORKDIR/device.json"
```

Create that file with `python3 scripts/device_credentials.py import` after `device devkit key` or `device devkit create`, or point this variable to an existing credential file. The following JSON is a schema example, not usable credentials. Do not ask the user to paste either value:

```json
{"eui":"REPLACE_WITH_16_HEX_EUI","deviceKey":"REPLACE_WITH_32_HEX_DEVICE_KEY"}
```

After saving the file, restrict access and verify that the required configuration exists without printing its contents:

```sh
chmod 600 "$CODECRAFT_DEVICE_FILE"
: "${CODECRAFT_API_ORIGIN:?Set CODECRAFT_API_ORIGIN to your actual service origin}"
test -r "$CODECRAFT_DEVICE_FILE"
```

Keep the credential file out of version control. When no private device file exists, retrieve the existing development device with the onboarding workflow before a live call. Create a device only when that account has none. A live capability call must not create another identity, alter the account, or add quota.

The request header is `Authorization: Device <Base64(EUI:DeviceKey)>`. Base64 is encoding, not encryption. The scheme is `Device`, not `Bearer`; do not pass a DeviceKey as an SDK's `api_key`. Only the public API origin and device credentials are required.

## Errors and retries

- HTTP 400/413: check input format and limits. Validation that fails before transmission does not invoke the service.
- HTTP 401: credentials may be invalid or quota may be exhausted. Do not infer the cause from an "invalid token" message alone.
- HTTP 402: device quota is unavailable. Do not create another identity or replenish quota automatically.
- HTTP 403: the device is disabled or access is forbidden. Do not switch identities to bypass restrictions.
- HTTP 404: the API or asset is unavailable. Assets belonging to other devices also return 404.
- HTTP 429: rate or quota limit reached. Respect the limit.
- HTTP 502/503: the service is temporarily unable to complete the request.
- A timeout, interrupted stream, or missing response can leave execution and charges uncertain. Report the uncertainty; do not automatically resend a billable request or switch models.

Scripts do not retry automatically, follow redirects, or print raw error bodies, request headers, or credentials. Report success only when the command exits with code 0. On failure, check stderr and retain valid existing output. A single call already authorized by the user does not require another confirmation just because this skill is used; an uncertain outcome does not authorize a repeated operation.

AI capabilities share the device's monthly free allowance. Allocation and monthly renewal are controlled by the service; this skill does not replenish quota. Quota units are not currency or an invoice amount. See [free allowance estimates](onboarding.md#free-allowance) for monthly per-device calls and monthly totals across five devices.

When Content-Length is provided, the received byte count must match it. Oversized or interrupted responses fail without an automatic retry. The client removes incomplete output files it created and never overwrites an existing file.
