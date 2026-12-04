---
name: codecraft-capabilities-ota
description: Manage your own CodeCraft community OTA firmware (products, versions, staged rollout, upgrade events) with your CodeCraft Access ID and Access Key, and integrate device-side update check, download and reporting, including complete Arduino-ESP32 and ESP-IDF examples for ESP32-S3 and ESP32-S31. Includes board-specific Wio Terminal rpcWiFi notes. Use to publish or query firmware versions and upgrade logs; not for USB/serial flashing, internal products, or other users' firmware.
metadata:
  version: "1.2.2"
  api-version: "v1"
---

# CodeCraft OTA

## Roles

- **Firmware owner (workstation or Agent):** creates community products, uploads and publishes versions, controls the rollout, and reads upgrade events for your own releases. Authenticated with the same Access ID and Access Key used for CodeCraft Hub. Use the helper below and the [owner API](references/api.md). The same account provisions each device's EUI/DeviceKey (end users do not need to sign in).
- **Device (MCU or Linux):** checks for an update, downloads the image, verifies it and reports the result. Authenticated with the device's own EUI/DeviceKey. Read [device integration](references/device-integration.md); the helper script is not a device runtime.

Installing this skill grants no access. Run only the operations the user asked for. Publishing, promoting, yanking, rollout changes and deletions affect devices in the field: obtain the user's explicit approval for each of them, then add `--confirm`.

## Device credentials (required before OTA)

Community OTA check/download/report always uses Device auth. There is no anonymous path. The owner account mints credentials once per device and burns them into the firmware or protected storage; the person flashing the board does not need a separate CodeCraft login.

**Two origins.** Owner calls (products, releases, rollout, events, `devices provision`) use the Fleet host. Device check, download and report use the API gateway for the same environment. Do not put the Fleet host in firmware.

| Environment | Owner `CODECRAFT_API_ORIGIN` | Device firmware origin |
| --- | --- | --- |
| production | `https://codecraft-fleet.seeed.cc` | `https://api-gateway.seeed.cc` |
| test | `https://test-codecraft-fleet.seeed.cc` | `https://test-api-gateway.seeed.cc` |

If the user names the test Fleet host, set `CODECRAFT_API_ORIGIN` to that host for owner commands, and set the firmware origin to `https://test-api-gateway.seeed.cc`. Do not mix production and test, and do not invent other hosts. `devices provision` prints `device_origin`; copy that value into firmware.

Do not ask the user for a MAC, EUI or serial number. The user does not know it. Ask them to plug the target board into this computer with a USB data cable, then read the MAC yourself and pass it to `devices provision`. The only other input is a private output path for the credentials file. When not using the production host, also set the Fleet origin for that environment. `product_type` defaults to `dev-board`; pass `--product-type` only when the user names a different enabled code.

### Read the MAC from the board

1. Tell the user to connect the board to this computer with a data cable (not a charge-only cable) and reply when it is plugged in. If you can, list serial ports before they plug it in.
2. After they confirm, list the ports again. On Linux use `/dev/ttyUSB*` and `/dev/ttyACM*`. On macOS use `/dev/cu.usbserial*`, `/dev/cu.usbmodem*`, `/dev/cu.wchusbserial*` and `/dev/cu.SLAB_USBtoUART*`. On Windows list `COM` ports with `Get-CimInstance Win32_SerialPort`. Run this on the OS that owns the USB device; WSL does not see a port that is attached only to Windows.

   ```sh
   python3 -c 'import glob; print("\n".join(sorted({p for pat in ("/dev/ttyUSB*","/dev/ttyACM*","/dev/cu.usbserial*","/dev/cu.usbmodem*","/dev/cu.wchusbserial*","/dev/cu.SLAB_USBtoUART*") for p in glob.glob(pat)})))'
   ```

3. Also list network interfaces before and after the plug-in. Use the serial port or interface that appeared. If several new ports appeared, ask which cable they just connected. Do not pick an unrelated port, and do not ask them to read a MAC off a label. A USB-UART adapter serial number is not a MAC.
4. Read the address from the device that just appeared. Normalize `aa:bb:cc:dd:ee:ff` or `AA-BB-CC-DD-EE-FF` to 12 lowercase hex characters. Do not invent a MAC, and do not continue to `devices provision` without one.

   **Espressif.** On a new serial port, read the factory MAC. This does not erase or flash the chip. `python3 -m esptool` is the esptool module (an active ESP-IDF environment already provides it). If it is missing, install it with `python3 -m pip install --user esptool` and run the read again.

   ```sh
   python3 -m esptool --port PORT read-mac
   ```

   If that command is rejected as unknown, run `python3 -m esptool --port PORT read_mac`. Take the `MAC:` line. If the port does not respond, ask them to replug and, on ESP32-S3 or ESP32-S31, hold BOOT while plugging in, then read again. If esptool still cannot sync, the board is not Espressif; use the non-Espressif path below. Do not keep retrying esptool on it.

   **Not Espressif.** Do not use esptool.

   - If a network interface appeared with the plug-in (USB Ethernet, RNDIS or CDC-ECM), that interface address is the device MAC. Ignore `lo` and any interface that was already there, plus `docker*`, `veth*`, `br-*` and `virbr*`.
   - If nothing new appeared and this computer is the Linux board itself, read that board's own interface. Prefer `wlan0`, then `eth0`, then the first remaining physical interface.
   - Linux: `/sys/class/net/<iface>/address`. macOS: the `ether` line of `ifconfig <iface>`. Windows: `(Get-NetAdapter -Name '<iface>').MacAddress`.

   ```sh
   python3 -c 'import pathlib; root=pathlib.Path("/sys/class/net"); skip=("lo",); print("\n".join(sorted(p.name+" "+(p/"address").read_text().strip() for p in root.iterdir() if p.name not in skip and not p.name.startswith(("docker","veth","br-","virbr")))))'
   ```

   If there is only a non-Espressif serial port and no network interface, ask the user to connect the board so its network interface is visible here, or to run this agent on the board, then read the address the same way. Still do not ask them to type a MAC.

Owner calls use the same Access ID and Access Key already used for CodeCraft Hub. Write each value into its own private file and export the paths. Do not print the values, and do not ask the user to copy a browser cookie.

```sh
umask 077
mkdir -p "$HOME/.config/codecraft"
printf '%s' "$ACCESS_ID" > "$HOME/.config/codecraft/access-id"
printf '%s' "$ACCESS_KEY" > "$HOME/.config/codecraft/access-key"
chmod 600 "$HOME/.config/codecraft/access-id" "$HOME/.config/codecraft/access-key"
export CODECRAFT_ACCESS_ID_FILE=$HOME/.config/codecraft/access-id
export CODECRAFT_ACCESS_KEY_FILE=$HOME/.config/codecraft/access-key
```

```sh
python3 scripts/ota.py devices provision \
  --mac MAC_READ_FROM_THE_BOARD \
  --out /absolute/private/path/device-credentials.json
```

Stdout returns `eui`, `mac`, `product_type`, `binding_id`, `device_origin` and `credentials_file` only. The DeviceKey is written solely into that private JSON file (`chmod 600`, never commit it, never paste it into prompts). Copy `eui` / `device_key` into the device `config.h` (or NVS). Set the device `CODECRAFT_API_ORIGIN` to `device_origin` (production `https://api-gateway.seeed.cc`, test `https://test-api-gateway.seeed.cc`). The credentials file field `api_origin` is that same gateway. Keep the credentials file offline. Same owner + same MAC while still bound on **that** Fleet origin reuses the EUI and rotates the DeviceKey.

When `/check` (or download/report) rejects the Device credential: the DeviceKey is rejected. Typical cause is a stale key, or firmware pointed at the Fleet host or the other environment's gateway. Stop retrying with the board's old EUI/DeviceKey. Re-run `devices provision` against the Fleet origin configured for this session, burn the new credentials, and set the firmware origin to the printed `device_origin`. Do not invent hosts or invent a new MAC to bypass this.

List devices already bound to the account (for staged rollout allow lists):

```sh
python3 scripts/ota.py devices list
python3 scripts/ota.py devices pairing-code
```

`pairing-code` alone is only for a device-side claim UX; prefer `devices provision` on the workstation when burning credentials.

## Firmware requirements

A device can only update over the air if its firmware carries an update client, a version constant and flash with two application slots. For ESP32-S3 and ESP32-S31 use the complete examples: [Arduino OTA example](references/arduino-example.md) (`assets/codecraft_ota_example/`) and [ESP-IDF OTA example](references/esp-idf-example.md) (`assets/codecraft_ota_idf_example/`). For other stacks, follow [device integration](references/device-integration.md). For **Wio Terminal only** (`rpcWiFi` / RTL8720 eRPC), also read [Wio Terminal rpcWiFi notes](references/wio-terminal-rpcwifi.md). Do not apply those rpcWiFi rules to ESP32 or other boards; do not copy ESP `setHandshakeTimeout` / `NetworkClientSecure` patterns onto Wio. Build the application image with the version already set, and keep the matching `--version` in mind when uploading.

## Setup for the owner helper

Requires Python 3.10+ and the standard library only. Run commands from this installed skill's root directory (the directory containing this `SKILL.md` and `scripts/`), in a POSIX shell. On Windows, use WSL.

The user supplies the Fleet origin when it is not production. Owner calls authenticate with the Hub Access Key.

- `CODECRAFT_API_ORIGIN`: HTTPS origin without a path (HTTP only on loopback). Default `https://codecraft-fleet.seeed.cc` — owner calls only. Device check, download and report use the paired gateway (`https://api-gateway.seeed.cc`, or `https://test-api-gateway.seeed.cc` when this origin is the test Fleet host). Optional `CODECRAFT_DEVICE_ORIGIN` overrides that gateway. Do not invent hosts.
- `CODECRAFT_ACCESS_ID_FILE` and `CODECRAFT_ACCESS_KEY_FILE`: private files with the Access ID and Access Key. Never print them.
- `CODECRAFT_ACCESS_TOKEN_FILE`: optional user-center access token, used only when the Access Key files are not set.

```sh
export CODECRAFT_API_ORIGIN="${CODECRAFT_API_ORIGIN:-https://codecraft-fleet.seeed.cc}"
```

The helper only talks to the configured origin, rejects redirects, never retries, and prints JSON on success. A nonzero exit means failure; report stderr and do not repeat a write until you have queried the current state.

## Query

Uppercase words below are values to replace; they are not literal arguments. Run only the commands the task needs.

```sh
python3 scripts/ota.py products list
python3 scripts/ota.py releases list --product-key PRODUCT_KEY
python3 scripts/ota.py rollout get --release-id RELEASE_ID
python3 scripts/ota.py rollout devices-list --release-id RELEASE_ID
python3 scripts/ota.py events --release-id RELEASE_ID
python3 scripts/ota.py events --eui DEVICE_EUI
```

Lists accept `--limit` (1–100) and `--cursor` (the `next_cursor` of the previous page). `events` with neither `--release-id` nor `--eui` lists upgrade events for your own releases; it also accepts `--event` with one of `check`, `download_ok`, `download_fail`, `apply_ok`, `apply_fail`. Events are limited to your own releases and are kept for a limited period.

## Publish a version

Follow the order below. Each step is a separate authorized operation; do not run alternatives together.

1. Create the product once. For an app published to the community, `PRODUCT_KEY` is that application's ID: the numeric path segment in the Fleet address `/ota/<id>` (for example `/ota/128783` means `128783`). Read it from that address; do not invent one. The key matches lowercase letters, digits, `.`, `_`, and `-`. If the product already exists, creation returns HTTP 409 and you can continue with `releases list`:

   ```sh
   python3 scripts/ota.py products create --key PRODUCT_KEY --name "PRODUCT NAME"
   ```

2. Choose the next version with the helper instead of computing it by hand. It scans every release of the product (all statuses, all pages) and compares versions numerically, so `1.0.10` is higher than `1.0.9`. A product with no releases starts at `1.0.0`. Use `--bump minor` or `--bump major` only when the user asks:

   ```sh
   python3 scripts/ota.py releases next-version --product-key PRODUCT_KEY
   ```

   Devices update only to higher versions, so `1.0.1` follows `1.0.0` and `1.0.2` follows `1.0.1`. The version compiled into the firmware must equal the uploaded `--version`, because devices send their built-in version as `current_version`. Set it in the firmware first, then build. The upload command refuses a version that is not higher than the existing ones (`--allow-lower-version` exists only for a deliberate backport).

3. Upload the image as a draft. The client computes the SHA-256 itself. `--file` is the application image of the firmware (not a merged factory image, bootloader or partition table), up to 16 MiB:

   ```sh
   python3 scripts/ota.py releases upload --product-key PRODUCT_KEY --file FIRMWARE_FILE --version VERSION --notes "RELEASE NOTES"
   ```

   Optional: `--min-compatible-version` (devices below it are not offered this release) and `--mandatory`. A draft reaches no device. Its rollout starts as an empty allow list, so even after publishing, no device receives it until the rollout is widened.

4. Publish, then choose who receives it, after the user approves. For automatic upgrade of all devices (for example `1.0.0` to `1.0.1`, later `1.0.2`), publish and then promote:

   ```sh
   python3 scripts/ota.py releases publish --release-id RELEASE_ID --confirm
   python3 scripts/ota.py releases promote --release-id RELEASE_ID --confirm
   ```

   A promoted (full) release is offered to every eligible device running a lower version; a device on `1.0.0` is offered the highest full version, so it may skip intermediate versions. Promote the current release before publishing the next staged one, because only one staged (non-full) release can be published at a time. For a limited rollout, add devices bound to your account to the allow list (`rollout devices-add --release-id RELEASE_ID --kind allow --eui DEVICE_EUI --confirm`) or use `rollout set --release-id RELEASE_ID --mode percent --percent N --confirm` before publishing, and promote later. A `deny` entry always wins.

5. Observe the result with `events --release-id RELEASE_ID`. Stop distribution with `releases yank --release-id RELEASE_ID --confirm`; yanking stops new offers but does not roll back devices that already updated.

Only drafts can be deleted with `releases delete`; a product can be deleted only when it has no releases (`products delete --key PRODUCT_KEY --confirm`). Use `products update --key PRODUCT_KEY --status disabled --confirm` to stop offering a product.

## Limits and failure handling

- One non-full published release per product at a time; a duplicate version, an invalid state change or a second staged release returns HTTP 409.
- Community uploads have a small daily limit; HTTP 429 means it is exhausted. Do not create new accounts or products to bypass it.
- A timeout or interrupted upload can still have created the draft: list releases before uploading again. No command retries automatically.
- A Device-auth rejection on `/check` is not a missing product or rollout problem: re-provision against the current Fleet origin and point the firmware at the paired gateway. Do not keep calling `/check` with the previous board credentials, and do not treat it as a publish/rollout issue.
- Do not claim a device updated until `apply_ok` appears in its events. A published release is not proof that any device installed it, and this skill does not establish hardware support for a board.
- The service chooses what is offered to each device. There are no model, provider, endpoint or routing options.
- **Wio Terminal only:** serial stopping at `check product=` is usually a local rpcWiFi/eRPC hang (`setHandshakeTimeout` before connect), not an empty catalog — see [Wio Terminal rpcWiFi notes](references/wio-terminal-rpcwifi.md). Mid-download `early EOF` is usually `Stream` read timeout, not a bad SHA.
