# External SenseCraft CLI

[sensecraft-cli](https://github.com/Seeed-Solution/sensecraft-cli) is maintained by Seeed-Solution. Use its published [npm package](https://www.npmjs.com/package/@seeed-studio/sensecraft-cli) and official bundled Agent Skill for SenseCraft platform tasks. This repository supplies setup and task-routing guidance; command implementation, authentication and platform HTTP calls belong to that external project.

Node.js 16+ is required. Installation downloads the platform binary; native firmware development does not require this optional Agent-host tool. This repository does not pin a SenseCraft CLI version. Install the published npm package, then confirm the executable provides the commands required by the current task.

## Install and select the executable

Invoke the published package directly without replacing another global installation:

```sh
npx --yes @seeed-studio/sensecraft-cli --version
npx --yes @seeed-studio/sensecraft-cli --help
```

For a persistent global installation, the upstream-supported command is:

```sh
npm install -g @seeed-studio/sensecraft-cli
sensecraft-cli --version
```

A scoped installation also works with `npm install --prefix <external-tools-directory> @seeed-studio/sensecraft-cli`; invoke its `node_modules/.bin/sensecraft-cli` directly. Keep that directory outside the reference repository. Verify the actual executable, since an existing global command can resolve to a different release. Review the installed release's help and Skill before using it. See the [official install guide](https://github.com/Seeed-Solution/sensecraft-cli/blob/main/INSTALL.md) for supported platforms and configuration locations.

## Load the official Skill

After npm installation, the entry is `@seeed-studio/sensecraft-cli/skills/sensecraft-cli/SKILL.md` under the selected installation's `node_modules`. For a global installation, `npm root -g` locates that parent. Link or copy the complete `skills/sensecraft-cli` directory into the Agent host's supported user Skill directory, keeping its `references/` and nested `create-app/` intact. Use the Skill shipped with the selected executable version. Do not maintain another copy of this Skill or its implementation in the hardware repository.

Read that entry before a SenseCraft task, then its product-specific reference. A request to turn a local project into a Hub app uses the official nested `create-app/SKILL.md`. Repository commands remain `codecraft`; the separately maintained external tool is invoked through its own CLI. External installation and Skill registration do not authorize login, cloud writes or hardware writes.

## Task routing

| Task | Official command group |
| --- | --- |
| Devices, groups and telemetry | `device`, `group`, `data` |
| CodeCraft Hub applications | `app`; official create-app Skill for local-project handoff |
| Platform model library | `model` |
| Files and firmware upload | `file`; `firmware` supplies upload advice |
| Cloud-device deployment | `cloud` |
| reCamera platform/deploy-page assistance | `recamera` |
| Account setup for an authorized platform task | `auth` |
| SenseCraft AI online training / dataset capture | **Not this CLI.** Use [`skills/sensecraft-ai-training`](../../skills/sensecraft-ai-training/SKILL.md) (train-api + Device Flow JWT). Access Key `/openapi` does not authorize training. |

Use the selected version's `--help` and the official Skill for arguments, authentication and result handling. Keep credentials in the external tool's supported configuration location, outside source, project profiles and locks. Native board builds, source facts, toolchain selection and physical acceptance remain governed by the hardware repository. Platform upload advice is not proof of hardware compatibility, a successful build or a physical flash.

The verified command list does not contain replacements for the CodeCraft LLM, ASR, TTS or image-generation APIs. In particular, `image --help` describes a prompt for the Agent to write SVG, not the existing inference service. Those CodeCraft client Skills and their package-owned contracts therefore remain separate. Introducing this platform tool does not register a synthetic service implementation or claim those APIs have migrated.

MQTT connection planning lives in `codecraft-capabilities-mqtt`. That Skill does not call this CLI. The active organization ID, device EUI, `device_key` and saved Access Key are obtained with the official SenseCraft CLI. Command syntax, authentication and response fields are documented in [sensecraft-cli](https://github.com/Seeed-Solution/sensecraft-cli). This repository does not copy those commands. The user password is the saved Access Key, not `key_id`. The device password is `device_key`, not the devkit `token`.

## CodeCraft Device API onboarding

Each standalone client maintains its complete onboarding flow inside its own
package; start with the selected Skill, for example
[codecraft-capabilities-llm onboarding](../../skills/codecraft-capabilities-llm/references/onboarding.md).
That flow covers the three runtime inputs: API origin, EUI and DeviceKey.
Existing configurations do not require another account login or device creation.
The CLI supplies development-device credentials; local import is independent of
CodeCraft API availability.

When an official Hub application is generated, declare `api_origin`, `device_eui`,
`device_key` and `org_id` in the firmware `precheck_fields` for the post-flash
write, but do not mark those keys required for the Hub web user. Hub fills them
from the signed-in account and the selected Dev Kit. Also set Hub
`sensecraft_capabilities` to the matching official values. Do not put
`sensecraft_capabilities` into hardware `app-config.json`. Use
`sensecraft-cli firmware import-release` so the official capability
list and optional wifi fields are written on the Hub flash block. Import
rejects a release whose firmware contains an official Device API path and is
missing any of the four keys. Before that step, confirm
`sensecraft-cli firmware --help` lists `import-release`.

For an application that calls its own third-party or private service (for
example a DeepSeek API key), every value the user must supply (the credential,
a service address, any parameter the application cannot run without) stays in
`precheck_fields` with `"required": true`, otherwise the Hub dialog lets the
installer flash without it. This is separate from the optional official keys
above. `firmware merge` lists every field that is not required and has no
default under `warnings`; review each one.

Muse Gadget firmware (built with the Muse Gadget SDK and uploaded as
`muse-gadget.bin` with `muse_gadget: true`) follows the same rule. A Muse
project also has an `app-config.json`; it declares the user's Muse SDK token as
`sdk_token` with `"type": "string"`, `"secret": true` and `"required": true`,
and no default or value, and the Hub flash block carries the same declaration in
`precheck_fields`. Hub shows the token input only for this declaration;
`muse_gadget: true` alone does not.

Never compile the SDK token into the firmware: not through an
`sdkconfig.sdk_token` fragment, `CONFIG_GADGET_SDK_TOKEN` or a source constant.
Anyone who gets the image can read it. Build `muse-gadget.bin` without a token;
the installer types the token in the Hub flash dialog and Hub writes it to the
device after flashing, so it never goes into source, the released image or the
manifest. `sensecraft-cli file upload --type 4`, `app create` and `app update`
refuse a firmware that contains a high-confidence plaintext secret, including a
full `mgst_` token. Do not hand-write `post_flash_config` for Muse: `app create` and `app update`
read the app-config embedded in the firmware image, fill `post_flash_config` and
any missing `precheck_fields` from it, and reject a firmware that does not
declare `sdk_token` as a required secret. Do not modify a remote Muse SDK
repository for this. After downloading the Muse Gadget SDK locally, run
`python3 platforms/esp-idf/muse_gadget/integrate.py <muse-sdk>` from this
repository. The script copies `codecraft_config` into that checkout, writes
`app-config.json`, and hooks the existing Muse console so `{` lines are
answered by the shared-console service; see
[Shared console](esp-application-configuration.md#shared-console). Re-run the
same command after an SDK update; `--check` fails when the checkout is not
integrated. Keep the Muse console's `>sdk_token=` command as well, so the
token still arrives when Hub falls back to it. A Muse image built without the
embedded app-config has not adopted this write path and falls back to the
legacy `>sdk_token=` write. See the official Skill's `tool-blocks.md` for the
complete Muse flash block.

The CLI supplies development-device credentials and does not export the Device
API origin. After an active profile exists, list the development device and run
`device devkit key`. Browser login and `auth add` do not return a DeviceKey.
The published device gateway is production `https://api-gateway.seeed.cc` and
test `https://test-api-gateway.seeed.cc`. An existing `CODECRAFT_API_ORIGIN`
wins. Do not add a repository CLI proxy, parse private CLI configuration or
invent another host. Automatic CLI endpoint discovery remains
[OPT-22](optimization-plan.md), not an implemented Skill feature.

## Offline verification

On 2026-11-18, the published 0.5.0 executable passed 12 invocations: `--version`, top-level `--help`, and help for `auth`, `app`, `model`, `file`, `cloud`, `device`, `data`, `group`, `recamera` and `image`. The official packaged Skill was installed into the Agent's user discovery directory. Verification used an empty temporary `SENSECRAFT_CONFIG_FILE`, with `SENSECRAFT_CLI_NO_UPDATE_NOTIFIER=1` and `SENSECRAFT_CLI_NO_ACTIVITY_NOTIFIER=1`. No login, business API, upload, publication or device operation was executed.

On 2026-12-16, a published executable that provides `firmware import-release` was checked offline for `--version`, top-level `--help`, `device --help`, `device devkit --help`, `device devkit create --help` and `firmware import-release --help`. That help still lists `device list`, `device devkit key`, and the `blank_device`, `xiao` and `grove_vision_ai` development-kit SKUs. `firmware import-release` is present. No login, business API, upload, publication or device operation was executed.

Ordinary repository validation must remain offline and must not install npm dependencies, inspect real credentials or call SenseCraft APIs. The external CLI owns its own tests; this repository does not duplicate its command implementation or introduce a forwarding CLI. The reviewed integration scope and remaining V0.2 work are tracked in the [TODO ledger](v0.2-todo.md).
