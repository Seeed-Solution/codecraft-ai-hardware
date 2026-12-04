# CodeCraft OTA owner API v1

All paths start with `/deviceapi/ota-services/v1`. Every JSON response uses the envelope `{"code":200,"msg":"success","data":...,"detail":null}`; a failure has a non-200 `code` that mirrors the HTTP status. Times are 13-digit Unix milliseconds. Owner calls manage only **community** products that belong to the authenticated account.

## Authentication and network

Owner calls send `Authorization: Basic base64(accessId:accessKey)` using the same Access Key as CodeCraft Hub. `Bearer <user-center access token>` is accepted only when that key is not configured. Devices use the `Device` scheme described in [device integration](device-integration.md). Never put the key or token in a URL, a command argument, a prompt or version control.

The helper reads the owner origin from `CODECRAFT_API_ORIGIN` (HTTPS origin without a path; plain HTTP only for loopback). Default owner origin `https://codecraft-fleet.seeed.cc` (same host as the Fleet admin UI). Test owner origin `https://test-codecraft-fleet.seeed.cc`. It reads the Access ID and Access Key from `CODECRAFT_ACCESS_ID_FILE` and `CODECRAFT_ACCESS_KEY_FILE`. The service resolves the key to the user-center user that owns the organization. Owner paths stay `/deviceapi/ota-services/v1/...` (and binding paths under `/deviceapi/device-management/v1/...`) on the Fleet origin. Device check, download and report use the paired gateway with the Device credential: production `https://api-gateway.seeed.cc`, test `https://test-api-gateway.seeed.cc`. `CODECRAFT_DEVICE_ORIGIN` overrides that gateway. It rejects redirects, ignores proxy settings, never prints the key or token, and never retries a failed write. The account is taken from the key: a request cannot name another owner, and a product, release or event that belongs to someone else is not accessible (HTTP 403 or 404).

## Device credentials

Community devices need an EUI and DeviceKey before they can call OTA. The owner account issues them; the end user does not sign in. Paths below are under `/deviceapi/device-management/v1`.

| Operation | Request |
| --- | --- |
| Create pairing code | `POST /bindings/pairing-codes` with optional `platform_code` (default `code_craft`); Bearer required. Returns `code` and `expires_at` (TTL a few minutes). |
| Claim credentials | `POST /bind/claim` with `pairing_code` or `ticket`, plus `product_type`, `mac` (12 hex), optional `fw_version` and `model`. No Device header. Success returns `eui`, `device_key` (only here), `binding_id` and binding metadata. |
| List bindings | `GET /bindings?status=&product_type=&eui=&mac=&limit=&cursor=` (Bearer); cursor pages only. |
| Create / poll ticket | `POST /bindings/tickets`, `GET /bindings/tickets/{ticket}` for a QR-style bind; ticket poll never returns `device_key`. |

Helper commands (preferred over raw HTTP when burning credentials on a workstation):

```sh
python3 scripts/ota.py devices provision --mac MAC_READ_FROM_THE_BOARD --out PRIVATE.json
python3 scripts/ota.py devices list
python3 scripts/ota.py devices pairing-code
```

`devices provision` writes the private JSON once (`eui`, `device_key`, `mac`, `product_type`, `binding_id`, `api_origin`) and prints a summary without the DeviceKey. Read `MAC_READ_FROM_THE_BOARD` from the USB-connected board as described in [SKILL.md](../SKILL.md); do not ask the user to supply it. `api_origin` and stdout `device_origin` are the device gateway, not the Fleet host. Same account + same MAC while still `bound` reuses the EUI and rotates the DeviceKey. A MAC bound to another account returns HTTP 409. Rollout allow/deny lists may only reference EUIs bound to the same owner account.

## Products

| Operation | Request |
| --- | --- |
| Create | `POST /products` with `product_key`, `scope="community"`, `name`, optional `board_family` |
| List | `GET /products?scope=community&limit=&cursor=` |
| Update | `PATCH /products/{product_key}` with any of `name`, `board_family`, `status` (`active` or `disabled`) |
| Delete | `DELETE /products/{product_key}`; only when the product has no releases |

`product_key` matches `^[a-z0-9][a-z0-9._-]{1,63}$`; `name` is 1–128 characters on one line; `board_family` allows letters, digits, `.`, `_`, `-` (up to 64). When a device sends `board_rev` and the product has a `board_family`, a mismatch means no update. A disabled product is not offered and cannot receive new versions.

## Releases

| Operation | Request |
| --- | --- |
| Upload draft | `POST /products/{product_key}/releases`, `multipart/form-data` |
| List | `GET /products/{product_key}/releases?status=&limit=&cursor=` (`draft`, `published`, `yanked`) |
| Publish | `POST /releases/{id}/publish` (draft to published; repeating it succeeds) |
| Promote | `POST /releases/{id}/promote` (published to full rollout) |
| Yank | `POST /releases/{id}/yank` (published to yanked; repeating it succeeds) |
| Delete | `DELETE /releases/{id}`; drafts only |

Upload fields: `file` (the image, up to 16 MiB), `version` (`MAJOR.MINOR.PATCH`, no pre-release suffix, unique within the product), `sha256` (lowercase hexadecimal digest of the file; the helper computes it), optional `notes`, `min_compatible_version`, and `mandatory` (`true` or `1`). A release object contains `release_id`, `version`, `status`, `mandatory`, `release_notes`, `min_compatible_version`, `rollout_mode`, `rollout_percent`, `size_bytes`, `sha256`, `content_url`, `created_at`, `updated_at` and, once published, `published_at`. A release list item also contains `apply_ok_count` and `apply_fail_count`, the number of successful and failed updates reported for that release.

A new draft has rollout mode `allowlist` with no entries, so nothing is offered until you choose recipients. Only one published release per product may be non-full at a time. Uploads count against a daily per-account limit (HTTP 429 when exhausted). An upload whose outcome is uncertain may have created a draft; list the releases before uploading again.

## Rollout

| Operation | Request |
| --- | --- |
| Read | `GET /releases/{id}/rollout` returns `mode`, `percent`, `salt`, `allow_count`, `deny_count` |
| Set | `PUT /releases/{id}/rollout` with `mode` (`allowlist`, `percent`, `full`) and `percent` (0–100, only for `percent`) |
| List devices | `GET /releases/{id}/rollout/euis?kind=&limit=&cursor=` |
| Add devices | `POST /releases/{id}/rollout/euis` with `kind` (`allow` or `deny`) and `euis` (1–500) |
| Remove devices | `DELETE /releases/{id}/rollout/euis` with `euis` (1–500) |

A device is offered a release when it is not on the `deny` list and it is on the `allow` list, inside the `percent` bucket, or the mode is `full`. Percent buckets are stable per device and release. Only devices bound to your account may be written to either list; one unbound EUI rejects the whole request with HTTP 403 and writes nothing. A yanked release cannot change its rollout. Device-list pages use the last EUI as the cursor.

## Events

`GET /events` returns upgrade events for your own releases. Optional `release_id`, `eui`, `product_key`, `event` (`check`, `download_ok`, `download_fail`, `apply_ok`, `apply_fail`), `from` and `to` (inclusive event time in milliseconds) narrow the list. Use `limit` with `cursor`, or `page` for numbered pages that include `total`. Items contain `id`, `eui`, `release_id`, `product_key` (the application ID for a community product), `event`, `detail` (short text reported by the device) and `created_at`. A `check` event is recorded when an update is offered. Events are kept for a limited period.

## Errors and retries

- 401: the token is missing, invalid or expired.
- 403: the operation or resource is not allowed for the account, including EUIs that are not bound to it.
- 404: the product or release does not exist for this account.
- 409: the state does not allow the change (duplicate version, second non-full published release, deleting a non-draft release or a product that has releases).
- 413: the firmware exceeds the size limit. 422: invalid parameters. 429: daily upload limit reached. 503: temporarily unavailable.
- Device routes (`/check`, download, `/reports`): a Device-auth rejection means the DeviceKey was rejected. Those routes are on the environment gateway, not the Fleet host. Re-provision on the current Fleet origin, burn the new key, and call the paired gateway. Do not treat this as a missing product, publish or rollout problem.

Do not retry a write automatically, switch accounts, or change product keys to bypass a limit. A timeout leaves the outcome uncertain: query the current state first.
