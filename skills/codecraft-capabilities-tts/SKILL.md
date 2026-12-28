---
name: codecraft-capabilities-tts
description: Synthesize text into WAV speech with CodeCraft Gadgets Cloud and optionally archive it as a device-authenticated link. Use for CodeCraft MCU/Linux TTS integration, device announcements, and spoken prompts; not for transcription or voice cloning.
metadata:
  version: "4.0.4"
  api-version: "v1"
---

# CodeCraft Speech Synthesis

## Device integration and onboarding

Use this skill to integrate the public API into MCU firmware or Linux applications, or to run an authorized diagnostic call. The device runtime needs its own EUI/DeviceKey, the Device API origin, and an HTTPS client. Python, Node.js, SenseCraft CLI, and host helper dependencies are not device runtime requirements.

Write the device application immediately. Read the origin, EUI and DeviceKey from private device configuration. Do not wait for the user to paste them, and do not put them in Git or in the chat.

## CodeCraft Hub firmware

When this capability is packed into a CodeCraft Hub firmware image, `app-config.json` must declare `api_origin`, `device_eui`, `device_key` and `org_id` in `precheck_fields`. Keep those four keys optional for the Hub web user. Hub writes them from the signed-in account and the selected Dev Kit. Do not ask the installer to type them, and do not omit `api_origin` or `org_id` just because the Device API call itself uses origin, EUI and DeviceKey. Do not put `sensecraft_capabilities` in `app-config.json`. Generate the Hub flash block with `sensecraft-cli firmware import-release`. `firmware merge` rejects a release whose image contains `/deviceapi/ai-services/v1/audio/speech` and is missing any of the four keys.

- Missing origin, EUI or DeviceKey: follow [device onboarding](references/onboarding.md) and fetch them on the workstation. Do not ask the user for an EUI or DeviceKey. Account login and `auth add` do not return a DeviceKey. An account Access Key is not a DeviceKey.
- Production Device API origin is `https://api-gateway.seeed.cc`. The test origin is `https://test-api-gateway.seeed.cc`, and only when the user selected the test environment. An existing `CODECRAFT_API_ORIGIN` wins. Export it before any helper call. Helpers do not choose a host.
- Native device development: read [MCU/Linux integration](references/device-integration.md) and the [capability API](references/api.md). Use the bundled [C header helper](assets/device_auth.h) where appropriate.
- Workstation diagnostics: use the optional scripts below. Installing a skill does not grant access. Invoke only operations included in the user's task. Do not create another device when `device devkit key` succeeds, and do not expand one call into a batch.

The service fixes the implementation for each capability. Do not send a `model`, provider, routing, or endpoint override. Do not disclose or infer underlying model names, provider identities or internal model IDs in explanations, examples, generated applications or logs. Describe the public capabilities, limits and free allowance only. Unsupported request fields are rejected.

## Free allowance

Read the [free allowance table](references/onboarding.md#free-allowance) for monthly per-device usage, monthly totals across five devices and LLM token examples. These features share one monthly device allowance; the listed counts are alternatives, not separate grants.

## Optional workstation helpers

Requires Python 3.10+; file-based calls use only the standard library. These dependencies apply to the helpers only.

Set `CODECRAFT_API_ORIGIN` to the origin without `/deviceapi`, and `CODECRAFT_DEVICE_FILE` to the absolute path of a private JSON file containing `eui` and `deviceKey`. See [authentication and network settings](references/api.md#authentication-and-network). Never place credentials in this package, prompts, command-line arguments, or URLs. Scripts send credentials only to the configured origin and reject redirects.

## Workstation command context

The examples use a POSIX shell on macOS or Linux, with Python 3.10+ available as `python3`. Run them from this installed skill's root directory (the directory containing this `SKILL.md` and `scripts/`). On Windows, use a WSL shell for these commands.

Create a separate working directory for user files:

```sh
export CODECRAFT_WORKDIR="${CODECRAFT_WORKDIR:-$HOME/codecraft-workspace}"
mkdir -p "$CODECRAFT_WORKDIR"
```

Fetch credentials with [device onboarding](references/onboarding.md) before a live helper call. Writing the device application does not wait on that fetch. File names below are example inputs: place the user's actual files at those locations or substitute their existing paths. Output paths must not already exist. Commands do not create input recordings or supply device credentials.

## Generate speech

Prepare the requested UTF-8 text and check the input limit. Generate a WAV file and return its location. Add `--archive` only when the task requires persistent storage or a device download link.

```bash
python3 scripts/speak.py --text-file "$CODECRAFT_WORKDIR/text.txt" --output "$CODECRAFT_WORKDIR/speech.wav"
# Alternative to the command above; do not run both for the same task.
python3 scripts/speak.py --text-file "$CODECRAFT_WORKDIR/text.txt" --output "$CODECRAFT_WORKDIR/speech.wav" --archive
```

The script reserves a new output file before the billable call and prints its path as JSON. Existing files are never overwritten. Complete WAV structure and PCM sample boundaries are validated; corrupt or truncated audio is rejected before archival.

## Limits and quota

- Each call costs 1000 quota units; input is limited to 500 Unicode characters at normal speed.
- WAV output only. MP3, streaming speech, and voice cloning are outside this skill's scope. Do not silently truncate, split, or regenerate text.
- Do not automatically retry billable calls. A timeout or interruption may leave execution and charges uncertain. If archival fails, retain the generated audio and handle archival separately.

## Archive and retrieve assets

Use `--archive` only when the task requires persistent storage or a device download link. It uploads the generated file and returns `asset_id` and a complete `content_url`. Every download requires the same device's Authorization header. The link remains usable while the file exists and the device retains access; it is not a permanent public URL.

If generation succeeds but archival fails, retain the generated file and retry only the archive operation when appropriate. Use its actual path in this command:

```bash
python3 scripts/device_api.py archive --file "$CODECRAFT_WORKDIR/speech.wav"
```

Download an existing asset to a new file. Replace `ASSET_UUID` with the ID returned by a successful archive request; it is not a literal argument:

```bash
python3 scripts/device_api.py download --asset-id ASSET_UUID --output "$CODECRAFT_WORKDIR/downloaded-speech.wav"
```

Browser media elements cannot set an Authorization header directly. Do not promise anonymous access or direct embedding. See the [asset API](references/api.md#asset-api) for response fields and failure handling.
