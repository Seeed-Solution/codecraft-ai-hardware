# Use CodeCraft with a coding agent

Codex, Claude Code, Pi, Cursor, ZCode, WorkBuddy, Muse and other general-purpose agents
use the same CodeCraft development Skills, project files and CLI workflow.
Choose an entry method your client provides. There is no client-specific build
implementation, mandatory plugin, MCP server or subagent arrangement.

For ESP-IDF builds, use the JSON result to inspect each native status, timing,
cache counter and log path. A failure before native dispatch can return
`error.type` and `error.message`. The field meanings and cache controls travel with
exported applications in the [portable build guide](application-workflow.md#esp-idf-incremental-builds-and-agent-diagnostics).

Client experience testing is left to users. This guide supplies common entry
instructions rather than a client certification matrix.

## First run from a repository link

The agent performs these steps. The user can give just a repository URL, a
board and a goal. Preserve the requested owner and the entire branch name,
including slashes. For this preview, a GitHub URL ending in
`/tree/feat/v0.5/upstream-cli-release` selects the following checkout.
Reuse a matching checkout if present. Otherwise clone into a new directory.

```sh
git clone --single-branch --branch feat/v0.5/upstream-cli-release https://github.com/Links17/codecraft-ai-hardware.git
cd codecraft-ai-hardware
git status --short --branch
```

1. Read [README.md](../../README.md) and [AGENTS.md](../../AGENTS.md) in
   that checkout. Ensure the five required Skills are available as described
   [below](#prepare-the-workspace). Use the workspace's guidance even when a
   client has an older installed Skill. Preserve existing applications and
   their locks. Only select an environment for a new application.
2. Identify the device and software stack from [the catalog](../../devices/AGENTS.md).
   Read the selected Device, Target and example requirements. Use an available
   compatible CLI for discovery and context. When there is no CLI yet, start
   from the files, then run discovery and context with the selected CLI.
3. If the user wants a plan first, cover the proposed result, implementation
   options, missing facts and acceptance checks. Ask only questions that affect
   the plan. For a planning-only request, stop here. If setup was also requested,
   prepare the applicable tools below. Present the plan before implementation.
   Never treat a setup request as permission to build, write a device or push.

For a **Watcher desktop weather display**, establish the location, weather
source, update interval and offline behavior. Check the
[display example](../../devices/sensecap-watcher/targets/examples/display_color_bars/main/CMakeLists.txt)
and [BSP selection](../../devices/sensecap-watcher/targets/examples/display_color_bars/bsp.cmake).
An interface prototype using clearly labeled sample data can start with
`display_color_bars`. Live weather requires a data path. Do not promise Wi-Fi,
HTTPS or JSON support from a display profile or substitute simulated readings
for requested live data. If extra dependencies are needed, explain the Full
route before a large installation. Leave unresolved requirements open.

### Select the environment

- Keep an existing application's backend. Honor explicit choices, a supplied
  trusted kit or a [configured signed source](lite-distribution.md#create-an-application).
  Respect offline restrictions. Never retry a failed trust check via another source.
- For a new project, match the host, Target, example, variant, required
  components and output. Prefer a [current local kit](#use-a-current-local-kit)
  when supplied and compatible. A per-board or single-profile kit can suffice.
  Check its bundled CLI's help after verification. A version string alone
  cannot establish which commands the kit supports.
- On macOS arm64 with no other trusted source selected, use the
  [pinned Mac preview](#prepare-the-mac-preview) for a matching ESP32-S3
  project and output. The user need not name Lite. Both kits include the
  CLI and support offline setup and factory images on eligible profiles.
  No global CLI, Rust, full ESP-IDF installation or `trust.json` is required.
- If the host, Target or scope does not fit, report the reason and explain
  the additional installation size before selecting Full. Follow the
  [normal workflow](application-workflow.md#esp-idf-lite) for an appropriate
  alternative. Preserve a requested Lite selection and any explicit Full
  choice. Other stacks use their own platform guidance.

### Use a current local kit

This workflow applies to Mac Lite Preview 2 and compatible local kits.
Keep the pristine kit for recovery. Use its independently trusted
`kit.json` SHA-256 as `PIN` and the absolute unpacked kit directory as
`KIT`. Verify the archive before
extracting it, then verify `kit.json` and the executable against the trusted
catalog's `cli_sha256` before running it. Stop on a mismatch. Follow the
[offline kit procedure](watcher-lite.md#start-from-an-offline-kit).

```sh
CLI="$KIT/codecraft"
"$CLI" lite kit list --kit "$KIT" --sha256 "$PIN"
"$CLI" setup --help
"$CLI" build-project --help
```

Pick the matching ID in `data.profiles` and set `PROFILE` to that exact ID.
For example, a Sticky display profile can be named `reterminal-sticky--epd_hello`
or `epd_hello`. Read the selected project's AGENTS.md, run discovery and
context with the bundled CLI, and check the captured components against the
goal. Stop before binding the application if the user asked for a plan first.

For an authorized setup, copy the pristine project to a fresh workspace.
Use a directory outside the kit. The CLI selects the matching profile
from the project lock.
This step installs locally without compiling or connecting to a board.

```sh
WORK="$(mktemp -d "$HOME/CodeCraft-App.XXXXXX")"
APP="$WORK/app"
cp -R "$KIT/examples/$PROFILE" "$APP"
"$CLI" setup --project "$APP" --auto --kit "$KIT" --sha256 "$PIN"
"$CLI" verify-project "$APP"
```

Check `data.backend` is `lite`, `data.status` is `passed` and the profile
matches. Report the kit transfer separately from local installation and
cache reuse. When continuing an installed Lite app, `"$CLI" setup --project "$APP" --auto`
checks it offline. Follow the [portable workflow](application-workflow.md#esp-idf-lite)
for supported edits. Run `"$CLI" lock-project "$APP"` after reviewing changes.
Use `"$CLI" build-project "$APP"` for an application BIN. When the user
requests a flashable factory image, choose a new output directory for
each build and run both commands.

```sh
"$CLI" build-project "$APP" --firmware factory --output "$WORK/ready"
"$CLI" firmware verify --root "$APP" "$WORK/ready"
```

Require both commands to succeed. Check for `passed` in the build
result (`data.results[0].status`), the image status (`data.firmware.status`)
and the independent verification result (`data.status`). Report
`firmware.bin` and `manifest.json` under `data.firmware.path`,
the digest and the write range. A factory image can overwrite persistent
data, including settings. Report hardware testing separately. Never flash
or publish on a build request.

### Prepare the Mac preview

Use a trusted copy of this guide and [Links17 Mac Lite Preview 2](https://github.com/Links17/codecraft-ai-hardware/releases/tag/lite-macos-arm64-preview.2).
The bundled CLI has an ad hoc signature and no Apple notarization. Stop
on any security prompt, download failure or digest mismatch. Keep system
protections enabled. Preview 1 lacks automatic setup and factory output.
Keep existing projects paired with their locked CLI.

Choose a single download. For reTerminal Sticky display development set
`PROFILE=reterminal-sticky--epd_hello` to select the [display kit](https://github.com/Links17/codecraft-ai-hardware/releases/download/lite-macos-arm64-preview.2/CodeCraft-Lite-Sticky-Display-macOS-arm64.zip).
Other matching profiles use the [multi-device kit](https://github.com/Links17/codecraft-ai-hardware/releases/download/lite-macos-arm64-preview.2/CodeCraft-Lite-macOS-arm64.zip), for example
`PROFILE=sensecap-watcher--display_color_bars`. Check the actual components
first. A display example alone does not provide live weather data.

Set `PROFILE` in the shell and run this block from the reference root.
To use an existing matching ZIP, set `ARCHIVE` to its absolute path.
When offline, stop if that file is missing. The following block checks
the archive before extraction and both the catalog and CLI before
execution. It only lists profiles.

```sh
(
  set -eu
  test "$(uname -s)" = Darwin && test "$(uname -m)" = arm64 || exit 1
  umask 077
  case "${PROFILE:?Select a matching profile first}" in
    reterminal-sticky--epd_hello)
      URL=https://github.com/Links17/codecraft-ai-hardware/releases/download/lite-macos-arm64-preview.2/CodeCraft-Lite-Sticky-Display-macOS-arm64.zip
      ZIP_SHA=9a64f8d3e4209c93af08b99c1fbbef0f09f134fdeb4ea312a67c19da310d0361
      PIN=bcfbb03c000c29c7109cd9bd9e17ec4b6254a9604464cab9c10a33c287c60c04
      ;;
    *)
      URL=https://github.com/Links17/codecraft-ai-hardware/releases/download/lite-macos-arm64-preview.2/CodeCraft-Lite-macOS-arm64.zip
      ZIP_SHA=c573fd1205b3f3e0aca75e8033d3f3ef202e323a037ae82076034a49a9f16f2d
      PIN=2e8946b8558b59b6067f7c34d6dce7efa944ee74d0192a0790cae5235d04f4a2
      ;;
  esac
  WORK="$(mktemp -d "$HOME/CodeCraft-Lite.XXXXXX")"
  cd "$WORK"
  if test -n "${ARCHIVE:-}"; then
    cp "$ARCHIVE" kit.zip
  else
    curl -q --fail --location --proto '=https' --proto-redir '=https' --retry 2 --output kit.zip "$URL"
  fi
  printf '%s  %s\n' "$ZIP_SHA" kit.zip | shasum -a 256 -c -
  unzip -q kit.zip -d kit
  cd kit
  printf '%s  %s\n' 5b8741614e3711581521955e5a90ad2575aa6edbad0bcd6fd1073751894eb46a codecraft "$PIN" kit.json | shasum -a 256 -c -
  printf 'KIT=%s\nPIN=%s\n' "$PWD" "$PIN"
  ./codecraft lite kit list --kit . --sha256 "$PIN"
)
```

Set `KIT` and `PIN` to the printed values. Use the bundled CLI by absolute
path. From the reference root, run discovery and context for the selected
Target, example and variant. For example, to inspect Sticky before building:

```sh
CLI="$KIT/codecraft"
"$CLI" discover --platform esp-idf
"$CLI" context --target esp-idf/reterminal-sticky --example epd_hello --task build
```

Match the exact profile in `data.profiles`. Read the selected export's
AGENTS.md and bindings. Check its captured dependencies and report any
missing capabilities. **Stop here for a plan-first request.**

### Implement the selected application

Follow [the local kit steps](#use-a-current-local-kit) with the verified
`KIT`, `PIN` and selected `PROFILE`. For requested Git tracking, inspect
the copied application's Git state and ignore rules. Initialize its own
repository, record a reviewed baseline and create a branch before editing.
Keep binaries, credentials, the SDK and other examples out of commits.
Leave the reference branch unchanged and keep private applications local.

Keep `main/main.c`. Additional C sources and headers may live beside it
within the [Lite scope](application-workflow.md#esp-idf-lite). Review
changes before relocking. Report the workspace, backend, build result,
verification and remaining limits. For subsequent work reopen the same
application and keep its lock. See the
[kit procedure](watcher-lite.md#start-from-an-offline-kit) for more examples.

## Prepare the workspace

For a Full application, open a CodeCraft reference checkout containing the
board catalog. For a signed ESP-IDF Lite template, use the exact trusted CLI
and [registry configuration](lite-distribution.md#create-an-application).
Select the target, example and any required variant before creation. The
signed template does not require a checkout or local IDF installation. For an existing exported application, open that application's root.
For Full, use [CLI installation](rust-cli.md) if CodeCraft is missing. The default installer
selects the latest formal Release, while an explicit version remains available.
Native SDKs are needed when preparing a build, not just to discuss an application.

The required development workflow packages remain develop, setup, build,
device-test and debug under skills/codecraft-development-*. Ideate, discover and
validate support their matching tasks. Follow the workspace's AGENTS.md for
availability and installation requirements. Install complete package directories
using the client's documented mechanism when it supports native Skills. Do not
copy an isolated SKILL.md and assume its workspace references become package-local.

Keep the hardware checkout or exported application accessible separately from
the client's installed Skills. These workflows use existing workspace documents;
they do not bundle a private copy of the board catalog. ReCamera SDK and cloud
capability packages retain their own independent usage instructions.

## Choose an entry method

| Client facility | Entry |
| --- | --- |
| Native Skill discovery | Select codecraft-development-develop, or describe the application task so the client can select it |
| Project instructions or rules | Add a short pointer to the workspace's existing Skill and workflow, using that client's documented rule format |
| Explicit file reading | Give the agent the workspace path and the reusable request below |

These are alternatives, not steps that must all be configured. A client-specific
rule only needs to point to the common workflow. Do not duplicate device facts,
build commands or contribution rules. Preserve existing user instructions; do
not replace a whole rule file to add CodeCraft. No client settings are changed by
reading this guide. Skill names in a request do not imply identical slash-command
or tool syntax across clients.

## Reusable request

Replace the workspace path and application request. For an existing application,
provide its root rather than the original reference checkout.

```text
Use CodeCraft to develop my application in <absolute workspace path>.
Read that workspace's AGENTS.md, then
skills/codecraft-development-develop/SKILL.md and
docs/development/application-workflow.md.
Follow their task routing and read additional guidance only when needed.
Preserve existing project choices, custom rules and my changes.
My application request: <describe the feature or application>.
```

The same text can be used as a project-rule pointer after removing the final
request line. Keep paths relative to the chosen workspace where the client
supports that; otherwise use its explicit absolute path. Do not hardcode the
location of another user's installation.

For example, a new application request can specify a selected E1001 and a desired
display interaction. An existing application request can ask to change a button
handler without reselecting a board. If the board is undecided, state the purpose
and known constraints; unknown accessories or revisions remain unknown.

## Continue development

The [portable application workflow](application-workflow.md) is the shared source
for workspace resolution, device context, application creation, locks, builds and
device-operation boundaries. The agent should reuse the current Target/example,
installed toolchain and task authorization where applicable.

Project intent, reviewed sources and build outputs stay in the existing project
files and records. Switching clients does not require a new profile, schema,
export or lock reset. A new agent can read the same project without the previous
chat transcript. Access to an actual device and a successful physical observation
remain separate from editing or compiling code.

If your client cannot follow a Skill link, point it directly at the corresponding
document in the workspace. If it cannot execute commands, use it for planning or
editing and run the commands in your own terminal; do not report an unexecuted
build as successful. If a specific client integration causes trouble, optionally
report the product/version, environment and concrete issue. There is no required
client test report or compatibility registration before using the workflow.
