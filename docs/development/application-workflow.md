# Portable application workflow

This guide applies to native projects and their exported workflow Skills. The
root AGENTS.md defines the current task scope. Repository contribution and release
maintenance additionally follow the reference repository's root routing table;
they are not application build prerequisites.

## Workspace entry and routing

Use the same workflow in Codex, Claude Code, Cursor, ZCode, WorkBuddy, Muse or
another agent with file and terminal access. The agent's Skill installation
directory is not a repository root. Start from the workspace explicitly supplied
by the user or the open project. From a subdirectory, find the containing
project.yaml or reference checkout; if more than one workspace is plausible,
clarify the location before writes. Do not scan unrelated personal directories.

- An application root contains project.yaml and codecraft.lock. Read its AGENTS.md,
  reuse its target/example/variant, and preserve its custom rules and current work.
- A reference checkout has the device/platform catalog and development Skills.
  Read its AGENTS.md, discover a Target if needed, and create a private application
  when the request is application development rather than a contribution.
- For a new application, follow the reference AGENTS.md first-run instructions
  before choosing tools. A verified Lite kit contains its own CLI and example
  workspaces. A [signed Lite template](#esp-idf-lite) can also create a workspace
  directly with a trusted CLI and configuration. Use a new directory outside
  installed Skills. Use the reference checkout for Full exports.

For an installed Skill, a link such as ../../docs/development/application-workflow.md
means the corresponding document under the selected workspace. Read the matching
workspace file instead of assuming the client's installation directory has that
relative layout. Use the selected workspace's guidance and available CLI commands;
do not copy board knowledge or overwrite local rules to repair a reference.

Use codecraft-development-develop as the general application entry. Read the
matching specialized Skill only when the current task needs it; retain the root
contract's required Skill availability. Skill references are instructions to read
guidance, not an assumption that every client has the same Skill invocation tool.

Choose the next action from the user's current state: ideate/discover for an
unselected application, develop for implementation, setup for missing environment,
build for compilation, debug for a failure, validate for scoped checks and
device-test for authorized physical work. Skip already settled decisions.

Run context with the matching task and selection, for example:

```sh
codecraft --root /path/to/workspace context --target esp-idf/reterminal-e1001 --example epd_hello --task develop
codecraft verify-project /path/to/application
codecraft build-project /path/to/application
```

The last command is for an authorized build after the normal source/environment
review and lock steps below; these examples are not a mandatory sequence.
Inspect `codecraft --help` when a command is unavailable and follow the existing
native guidance for that installed release. A missing terminal limits execution,
not planning; report what actually ran. A remote shell does not establish access
to local USB/serial devices. Changing clients does not require recreating a project,
refreshing a lock or repeating authorization that is still valid within scope.

## Selection and context

With a catalog, run `codecraft discover`, then `context --target <stack>/<device>`.
For a direct Lite export without a checkout, run these in the resulting project
before development. Its catalog is limited to the exported selection.
Use `--task ideate`, develop, setup, build, debug, device-test, discover or validate
to choose guidance. Every returned source is in the same dependency graph used
by exports, locks and evidence. Read the selected Device AGENTS, Target manifest,
Platform AGENTS and cited sources. Pins, revisions, resource bounds and accessory
compatibility remain unknown without the named source or observation.

## Project intent and source locks

Full is the CLI default. Use `new --target <id> --example <name> --output <new-directory>`
to create a Full workspace. Inside the reference checkout use `projects/<name>`.
`--brief` accepts JSON with name, purpose, target_users, scenarios and bom.
BOM entries contain item, quantity and source. Use null for unknown quantity
or source. project.yaml owns the brief. Relocking refreshes the generated
AGENTS region and preserves custom
rules outside it. Keep application work outside the reference implementations.

Creator project profiles and locks use schema 4. Use the standalone Rust CLI; Python and Cargo are not required for discovery, creation or source verification. Select optional cloud clients with
`--skills <selection.json>`, containing explicit Skill IDs, configuration,
environment decisions/reference names and resource limits. No credential values
belong in metadata. Read each selected package's SKILL.md and contract.json;
selection never authorizes a service call. When executing from an exported project,
apply its reviewed Skill configuration through the documented client flags; stored
environment decisions do not establish current authorization or availability.
Native-only projects carry no cloud
registry or client. Original import provenance remains immutable.

## ESP-IDF Lite

For a new ESP-IDF application, check the scope before installing tools.
Respect the user's chosen source. If the trusted reference checkout offers a
pinned Release kit for this host and no other source was selected, prefer
that kit automatically on an exact match. Respect an explicit Full
choice and keep an existing project's locked backend. Lite compiles the
application against a fixed set of headers, libraries and build settings.
Choose Full for a custom `--brief` or `--skills`, changes to the BSP, SDK,
component dependencies, CMake, compiler flags or partitions, or a feature
missing from the selected profile. Report any conflict with an explicit
Lite request.

Check the matching CLI's `setup --help` and `build-project --help`. The
automatic setup, multiple source files and Lite factory commands below
require a kit produced with the updated CLI. The earlier Mac preview
(`lite-macos-arm64-preview.1`) supports edits to the existing `main/main.c`
and application BINs only. Keep that preview with its pinned executable.
To migrate, obtain a newly verified kit, retain the original project and
reapply reviewed application edits to a fresh matching export.

With the updated CLI and a reference catalog, run
`codecraft lite candidates --target esp-idf/reterminal-sticky --interface display`
to find examples declaring the requested interface. Repeat `--interface`
when the same example must supply several capabilities. Check actual
availability in the verified kit or registry before choosing a profile.
Do not combine unrelated examples to satisfy a request.

### Use a verified offline kit

Follow the reference checkout's first-run instructions for the release URL
and pinned hashes. Use the verified bundled CLI for every command. With a
trusted catalog digest, `codecraft lite kit list --kit <directory> --sha256 <pin>`
checks the host and lists profiles. Match the Target, example and variant
in `data.profiles`. A Release ZIP does not require a signed registry.
For planning or setup alone, stop before `lite kit start`. For a requested
build, use `codecraft lite kit start --kit <directory> --sha256 <pin> --profile <id>`.
Open `examples/<id>` under the kit and follow [Build and switch](#build-and-switch).
Do not run `new` over an exported application.

### Install from a kit without compiling

For the updated CLI, set `KIT` to the absolute path of the verified kit,
`PIN` to the independently trusted SHA-256 of `kit.json` and `APP` to the
chosen pristine `$KIT/examples/<id>` or a pristine copy. Use a writable
copy and keep the original for recovery. On macOS run these commands once
setup is authorized.

```sh
"$KIT/codecraft" setup --project "$APP" --auto --kit "$KIT" --sha256 "$PIN"
"$KIT/codecraft" verify-project "$APP"
```

The CLI selects the exact Target, example and variant from the project
lock. It does not contact a registry, run a build or replace a Full
selection. Check `data.backend`, `data.status`, `data.profile` and
`data.installed_bytes`. An unbound project requires a pinned kit.
For an existing Lite installation, `codecraft setup --project . --auto`
checks it locally. If a source checkout omitted the installed SDK, supply
the matching kit and pin to restore that selection. Stop on a trust error.

### Select a signed template

Use the user's trusted CLI and configuration file. Check `codecraft new --help`
and `codecraft lite registry --help` for this workflow. The configuration path
comes from the user or `CODECRAFT_LITE_CONFIG`. The JSON file contains
`schema_version` 1, `source` (absolute directory or HTTPS registry),
`cache` (absolute private directory), the independently trusted Ed25519
`public_key` (64 lowercase hex characters), `channel` and a positive
`min_generation`. Keep credentials out. Use only a publisher trusted to
supply executable tools. Never infer a registry URL or trust a key supplied
by the download. Without configuration, skip registry access. Check the
independent kit route above before selecting Full. If the user requested
Lite and no trusted source is available, report the missing input.

Use the same configuration for listing and creation. These examples use
placeholders for the trusted file, exact case and new output directory.

```text
codecraft lite registry list --config <file> --target <id>
codecraft new --backend lite --lite-config <file> --target <id> --example <name> --output <new-directory>
```

Select only an exact match in `data.profiles` from the verified index for
the current host and running CLI digest. Pass `--variant <id>` for a variant
profile and omit it otherwise. `CODECRAFT_LITE_CONFIG` can replace
`--lite-config` on `new`. Never execute a CLI supplied by a registry.

For cache-only work add `--offline` to both commands. This skips the source
even for a local directory. Respect the user's network restrictions and never
retry an offline miss online. For later offline use, prefetch with
`codecraft lite registry fetch --config <file> --target <id> --example <name>`
and the same variant when applicable. Fetch is optional.

Creation installs the selected tools and binds the backend without compiling. Check
`data.profile`, `data.generation` and `data.index_sha256` on success.
`data.cache_hit` covers all required archives including the project.
`data.transferred_bytes` excludes registry metadata. These fields describe
acquisition separately from compilation or device verification.

### Build and switch

Read the exported AGENTS.md and selected context. Confirm
`resolved_toolchain.backend` in codecraft.lock is `lite`. Use
`codecraft verify-project .` and, for an authorized build,
`codecraft build-project .` directly. The project has its own tools for
offline builds. With the updated CLI, retain the selected example's
`main/main.c`. Additional `.c` and `.h` files go directly beside it.
Use a C++ profile for `.cpp` helpers and `.hpp` headers. Use quoted includes
for local headers and C linkage at the C/C++ boundary. Limit each filename
to 96 bytes. Use ASCII letters, digits, underscores and hyphens in the stem,
avoid a leading hyphen and ensure names are unique even when case is
ignored. Do not add source subdirectories, include another
implementation file or change the captured build lists in Lite.

After reviewing the application changes, run
`codecraft lock-project .` before rebuilding. Check `data.backend`,
`data.results[0].status`, `data.bin` and `data.image.sha256` for this attempt.
The default output is an application BIN. Use the
[factory workflow](#firmware-images-and-device-operations) for a complete
image. A Lite attempt invalidates any Full build receipt for this project.

If a profile is absent, an integrity check fails or the change exceeds
Lite's scope, explain the reason and offer Full explicitly. Never switch
silently or use files that failed verification.
For a deliberate switch in an existing application, activate the declared
ESP-IDF toolchain, explicitly register any new translation units in the
private project's `main/CMakeLists.txt`, review the inputs, run
`codecraft lock-project . --toolchain --backend full` and build again.
Preserve the original import and user edits.

## Build and validation scope

For Full, check `codecraft --help` for `doctor`. When available, run
`codecraft doctor --target <stack>/<device>` from the selected root before setup.
It reports the active toolchain and declared requirements without building or
changing locks. The published v0.5.0 CLI does not include doctor; use the Setup
Skill native checks with that version. Reuse a matching installation and
activate the toolchain declared by the Target in the build shell. ESP-IDF accepts the declared
release with optional `-dirty` local edits; the lock still fingerprints those
edits. Prereleases and post-release commits are different SDK versions, not
equivalent release matches. For a deliberate experiment with another release,
change the private application's Target requirement and review/relock its
environment; this does not establish support for the reference Target. An ESP32 Arduino
project uses its Arduino core/FQBN/library pins, not ESP-IDF commands. Use
`verify-project .` to inspect source integrity. After a reviewed source edit,
`lock-project .` keeps the previously resolved toolchain. For the first Full
build or a reviewed environment change, use `lock-project . --toolchain`.
Run `build-project .` for the authorized build. It checks the active toolchain
against the lock on every invocation.

Unchanged firmware and native build inputs/behavior need static/host checks,
not firmware compilation or toolchain installation. Repository contributors use
`validate --static`; affected native changes use scoped Target/example/variant
validation. Reference validation is unavailable in exported applications;
`build-project` enforces the application lock. The no-option repository
`validate` command runs all native builds and is reserved for explicit full-build
requests or changes affecting all Targets.

### ESP-IDF incremental builds and agent diagnostics

For Lite, `data.cache_hit` reports reuse of the entire application BIN.
When rebuilding multiple source files, `data.timings_ms.object_hits` and
`object_misses` are counts. A whole-image hit skips those stages. Editing a
shared header or changing the list of source files invalidates all of the
corresponding objects. After a cache integrity failure, preserve diagnostics,
check the project and package, then discard only the affected project's
`.codecraft/lite-objects` cache before retrying.

For Full, run `codecraft build-project .` in the same application directory
after reviewing and locking edits. Ninja keeps the build tree for the selected
example and variant.
CodeCraft enables ESP-IDF's compiler cache when `ccache` is available and
honors `IDF_CCACHE_ENABLE`. Use `IDF_CCACHE_ENABLE=0` for an uncached compiler
comparison. Ninja still performs incremental builds in that mode. Use a new
export and a dedicated empty `CCACHE_DIR` to measure a cold first build.

With the current BSP helper, SDK objects can be reused across export paths.
The adapter uses the native output directory as the ccache base when the caller
has no configured base. Paths of generated files can therefore be build-relative.
CMake maps the build directory in DWARF and
writes its local GDB substitution in `gdbinit/prefix_map`. Application source
paths and variant compile definitions retain their native meaning. ESP-IDF's
reproducible-build configuration uses its own debug mapping.

Codex, Claude Code, Pi and other shell-capable agents can read the same JSON
on stdout. Inspect the exit code and `data.results[].status` first. For Full application
builds, `data.timings_ms` breaks down initial project checks, the toolchain
probe, firmware build and final project checks. Firmware build time includes
the independent post-build source, SDK and image checks. Each dispatched
native command reports `duration_ms` and a workspace-relative `log`.
ESP-IDF's `build_metrics.logged_compile_steps` counts C, C++ and assembly
steps printed by the normal Ninja build, including cache hits.
`build_metrics.ccache` reports the recorded CMake configuration and per-command
hits and misses. Unavailable counters are JSON null, including when the caller
supplies a stats log. A no-change build can schedule zero compilation steps.
Use `data.results[].log` for compiler diagnostics on failure.

## Native composition

Keep board-specific BSP logic, examples and configuration directly under
devices/<device>/targets/. Keep shared stack helpers and components under
platforms/<stack>/. Application pages, state machines and tasks belong in the
application; do not copy shared components or introduce a cross-stack ABI.

For ESP-IDF, public BSP headers belong in include/ and private code in src/.
Each example's bsp.cmake, managed dependencies and Target source/dependency
scope must agree. Preserve native component registration and required system
components. Regenerate dependency locks through the declared native tools only
when those inputs actually change. Hold LVGL locks, keep callbacks non-blocking,
and stop every task/timer/callback before freeing its screen or hardware state.

## Hardware variants and evidence

Select only sourced Target variants. Preserve the selected variant through the
profile, native configuration, lock and build cases. A default is not panel
detection or proof of PCB revision. Changing assemblies requires the corresponding
sourced native inputs, explicit review and relocking. One variant's evidence
cannot certify another. Linux overlay compilation does not establish OS/kernel
or physical behavior; Arduino board-manager profiles do not prove revision
compatibility.

## Firmware images and device operations

For a requested unsigned, unencrypted ESP-IDF factory BIN, use the updated
CLI from the locked project root. Activate the native SDK for Full. Lite
uses the verified installed SDK without a separate ESP-IDF installation.
Choose a new directory under `.codecraft/` or outside the application.

```sh
codecraft build-project . --firmware factory --output .codecraft/factory
codecraft firmware verify .codecraft/factory
```

Check both the build status and `data.firmware.status`. Keep `firmware.bin`
and `manifest.json` together at `data.firmware.path`. Inspect the manifest's
write range before considering a device write. A factory image can overwrite
settings and calibration data in partitions between segments.

To reuse a current successful build, use `firmware plan --project <path>
--output <new-plan.json>`, `firmware merge --plan <plan.json> --output <new-dir>`,
then `firmware verify <dir>`. Planning requires the successful receipt and
native layout metadata. Never guess offsets or reuse a failed attempt.
Source `package` creates a source archive.

No build, merge, package or verification command flashes or publishes. Device
writes require explicit authorization and an identified board/port. Full-chip
erase requires a specific request. Diagnose failures before retrying. Report
metadata, host tests, native compilation, file transfer and physical observations
separately; preserve original logs, revision, timestamps and source digests.

## External platform operations

SenseCraft authentication, managed devices, telemetry, Hub applications, uploads
and cloud deployment use the official external @seeed-studio/sensecraft-cli and
its bundled Skill. Install it only for an authorized task needing it; verify the
selected executable version/help. It is not required for native development.
Read the installed official Skill for setup and platform operations. CodeCraft
inference clients use their own Device-authenticated APIs; platform credentials
are not interchangeable. Installing or exporting a Skill grants no API permission.
