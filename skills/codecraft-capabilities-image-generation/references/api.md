# CodeCraft Image Generation API v1

## Request and result

`POST /deviceapi/ai-services/v1/images/generations`

JSON fields: `prompt`, `n=1`, `size=WIDTHxHEIGHT` (default `1024x1024`), and `response_format=b64_json`. The raw response contains `data[0].b64_json` for this format. Native clients may request `response_format=url` and read `data[0].url` instead; this is a same-origin authenticated asset content path. Resolve it against the configured API origin and use the owning device's Authorization header. This option stores the generated image; the link remains usable while the asset exists and the device retains access. The script uses Base64 output only and does not fetch external result URLs.

Writes a new `--output` file and prints its path as JSON. PNG/JPEG/WebP containers and decoded pixel data are checked, with a 20 MiB size limit. The actual width and height must match the request, and only one frame is accepted. Corrupt, truncated, or mismatched files are rejected before archival. Existing files are not overwritten.

Each image costs 10000 quota units. Request one image with a prompt of at most 2000 Unicode characters. The size must match `WIDTHxHEIGHT` using positive decimal integers without leading zeros, and satisfy `262144 <= width * height <= 4194304`. The fixed per-image charge applies to every accepted size. The default remains `1024x1024`. Follow the host's image-generation tool-priority rules. Image editing, automatic resizing, asynchronous tasks, and batch generation are outside this skill's scope. Temporary result URLs are not persistent asset links.

## Image environment setup

The optional workstation helper requires Python 3.11+ and the Pillow version pinned in `scripts/requirements.txt`. From the installed image skill root, run these setup commands in a POSIX shell on macOS/Linux or WSL. They make no image-generation requests:

```sh
export CODECRAFT_WORKDIR="${CODECRAFT_WORKDIR:-$HOME/codecraft-workspace}"
mkdir -p "$CODECRAFT_WORKDIR"
python3 -m venv "$CODECRAFT_WORKDIR/.venv-image"
. "$CODECRAFT_WORKDIR/.venv-image/bin/activate"
python3 -m pip install -r scripts/requirements.txt
python3 -m pip check
python3 scripts/generate.py --help
```

Stop on a setup failure. If venv or pip is unavailable, follow your operating system's Python installation instructions; do not use `sudo pip`. Dependency installation needs access to the configured package index unless cached. In a new shell, set the same `CODECRAFT_WORKDIR` and activate the existing environment again with `. "$CODECRAFT_WORKDIR/.venv-image/bin/activate"`; repeated creation and installation are unnecessary. Run `deactivate` when finished.

After setup, configure device authentication below and provide the user's prompt file. Run only one generation command per requested image.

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

## Asset API

`POST /deviceapi/media-assets/v1/files` accepts multipart field `file`, up to 20 MiB. A successful response has `code=200`, `data.id` as a UUID, and `data.content_url=/deviceapi/media-assets/v1/files/{id}/content`. The script returns the asset ID and stable content link, without printing temporary signed URLs.

`GET /deviceapi/media-assets/v1/files/{id}/content` uses the same Device header and returns binary content without a redirect, with `Cache-Control: private, no-store`. Invalid credentials return 401, disabled devices return 403, and missing or other-device files return 404. Only full GET is supported; do not assume Range or HEAD support.

`--archive` explicitly makes a second request. If generation succeeds but archival fails, the command prints the local file path and exits nonzero. Never regenerate media just to obtain a link. `device_api.py archive --file` uploads an existing file; an upload timeout can also mean the asset was already created, so do not retry automatically.

`content_url` has no built-in signature expiry, but the file must still exist and the device must retain access. It contains no DeviceKey and is not anonymously accessible. Optional temporary `url` and `expires_at` response fields do not describe the stable content link's lifetime.

When Content-Length is provided, the received byte count must match it. Oversized or interrupted responses fail without an automatic retry. The client removes incomplete output files it created and never overwrites an existing file.
