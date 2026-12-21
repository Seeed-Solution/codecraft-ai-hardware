---
name: codecraft-development-build
description: Build native firmware with the locked ESP-IDF Lite or Full toolchain and run checks without flashing or publishing.
---

# Build

Start from the user's repository or application workspace, not this Skill's
installation directory. Read that workspace's AGENTS.md and
`docs/development/application-workflow.md` for workspace and task routing.
When installed elsewhere, resolve links below from the matching Skill path in
that workspace. If the workspace is unavailable, ask for its location and
continue independent work that does not depend on it.

First select the workspace. For a generated application, follow its AGENTS.md
and use `codecraft build-project .` after reviewing and explicitly locking
intended application/toolchain changes. Do not run repository-wide static or
reference Target validation for ordinary application edits.

For an existing reTerminal Sticky C project selected for the experimental
local Lite source workflow, follow `docs/development/lite-source.md` in the
reference checkout. Use the matching development CLI and trusted local
registry. Run `codecraft lite plan` with the pinned public key before
`build-project --from-source`. Preserve any existing project lock.
The following template workflow still applies to generated applications.

Check `resolved_toolchain.backend` in codecraft.lock. For
[ESP-IDF Lite](../../docs/development/application-workflow.md#esp-idf-lite),
use the matching trusted CLI and installed project tools offline. A signed
template is ready for `codecraft verify-project .` and `codecraft build-project .`
without SDK activation. Keep `main/main.c`. With the current CLI, add
supported sources and local headers directly alongside it. Compiling
`.cpp` requires a C++ enabled profile. After reviewing edits, run
`codecraft lock-project .` before rebuilding. Check the exit code,
`data.backend`, `data.results[0].status`, `data.bin` and `data.image.sha256`.
Report cache reuse separately from a fresh compile. The default Lite build
produces an application BIN and invalidates prior Full build receipts.

Mac Preview 1 only supports edits to `main/main.c` and application BINs.
For Previews 2 and 3, check the verified CLI's help before requesting current
features. Explain unsupported inputs before switching. For an explicit
switch to Full, register added translation units in the application's
CMake source list, activate the matching ESP-IDF environment,
review the inputs, run `codecraft lock-project . --toolchain --backend full`
and build again. Never silently fall back after a Lite failure.

For reference repository contributions, apply the [root validation policy](../../AGENTS.md).
Use this workflow for requested builds or changes affecting firmware/native build
inputs or behavior. Otherwise use static/host checks without native builds or
toolchain setup. Run `validate --static`, then `validate --target <id>` for
affected Targets; narrow by `--example` / `--variant` where applicable. Use
`--projects` when native export contents or build behavior changes. No-option
`validate` runs the complete software gate; reserve it for an explicit full-build
request or native changes affecting every Target. A missing required prerequisite
is not_run, never passed. No build command flashes or publishes. Diagnose failures
before retrying.

Commands use `codecraft <command>` from the selected repository or application root.
Read that workspace's AGENTS.md before acting.

For Full projects use `codecraft lock-project .` for reviewed source-only edits.
Add `--toolchain` for the initial selection or a reviewed change of environment.
Never bypass an application's lock with reference validation.

For a requested unsigned, unencrypted ESP-IDF factory image, use
`codecraft build-project . --firmware factory` with a compatible current
CLI. Keep Full activated for Full projects. Supported Lite projects use
their verified local SDK. The command creates a fresh directory by default.
For a custom destination, pass `--output <new-directory>`. Keep in-project
output under `.codecraft/`. Require a passed build and
`data.firmware.status` of `passed`. Return `firmware.bin` and
`manifest.json` under `data.firmware.path` with the reported SHA-256.
Report which persistent partitions the write range can overwrite. Do not
claim a device test or write to hardware.

For a separate delivery step after a successful build, use
`firmware plan --project <application> --output <new-plan.json>`,
`firmware merge --plan <plan.json> --output <new-release-directory>`, then
`firmware verify <release-directory>`. Reference builds select --target,
--example and, when applicable, --variant instead of --project. The plan requires
a current successful build receipt. Never relock or rebuild implicitly after
drift. See docs/development/firmware-images.md in the reference repository.

For ESP-IDF source selection and BSP dependencies, follow [native composition rules](../../docs/development/application-workflow.md#native-composition).
Keep ESP-IDF 6.0.2 application workspaces at pure ASCII real paths (no Chinese or other non-ASCII characters): non-ASCII paths corrupt `picolibc.specs` during compilation, and `codecraft` resolves symlinks to their real path, so symlinking from an ASCII path does not work around it.

For assembly selection, export and revision-specific evidence, follow [hardware variant rules](../../docs/development/application-workflow.md#hardware-variants-and-evidence).
