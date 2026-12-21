# ESP-IDF Lite for ESP32-S3

Lite is an opt-in experiment for developing an exported ESP32-S3 application.
A producer uses full ESP-IDF to build the example with its selected BSP and
components. A consumer edits the application and uses the packaged compiler
and fixed libraries offline. The updated CLI can also build and verify
an unsigned, unencrypted factory BIN without installing ESP-IDF or Python.

These instructions describe this checkout. Check the exact CLI digest and
command help before use. The earlier Mac preview
(`lite-macos-arm64-preview.1`) supports one editable C file and application
BINs only. Obtain a freshly produced kit for the commands introduced here.
Do not replace the executable inside a pinned kit.

- **Using a kit** — [verify it and start a profile](#start-from-an-offline-kit).
- **Creating a project from a signed registry** — [fetch one profile and build offline](lite-distribution.md).
- **Using an exported project** — [install a standalone archive](#set-up-a-standalone-archive-in-three-steps).
- **Producing a kit** — [run the comparison suite](#software-checks) or
  [capture a reference](#prepare-a-reference) and [assemble a kit](#create-a-local-kit).
- **Delivering a factory image** — [build, merge and verify](firmware-images.md#build-and-deliver-a-project-in-one-command).
- **Changing components or build settings** — [use full ESP-IDF](#switch-backends-and-recover).
  Full remains the default for `codecraft new`.

## Profile scope

The eligible ESP-IDF 6.0.2 Targets declare 30 examples on eight
ESP32-S3 boards. The ESP32-P4 D1001 uses Full and is excluded from Lite. Each of the three Indicator examples has two variants,
giving **33 build cases**. These counts describe the comparison matrix.
Check the results for each host and case before claiming compatibility.

| Target | Examples | Cases |
| --- | --- | ---: |
| [esp-idf/respeaker-lite](../../devices/respeaker-lite/targets/target.json) | `audio_meter`, `button_led`, `wifi_scan` | 3 |
| [esp-idf/reterminal-e1001](../../devices/reterminal-e1001/targets/target.json) | `board_health`, `epd_hello`, `sdcard_test`, `sht4x_battery` | 4 |
| [esp-idf/reterminal-e1002](../../devices/reterminal-e1002/targets/target.json) | `board_health`, `epd_hello`, `sdcard_test`, `sht4x_battery` | 4 |
| [esp-idf/reterminal-sticky](../../devices/reterminal-sticky/targets/target.json) | `button_hello`, `epd_hello`, `sht4x` | 3 |
| [esp-idf/sensecap-indicator](../../devices/sensecap-indicator/targets/target.json) | `button_backlight`, `display_color_bars`, `touch_read` for both `dx` and `gx` | 6 |
| [esp-idf/sensecap-watcher](../../devices/sensecap-watcher/targets/target.json) | `audio_tone`, `battery_status`, `camera_capture`, `display_color_bars`, `knob_input`, `mic_level`, `sdcard_test`, `touch_read` | 8 |
| [esp-idf/wio-tracker-l2](../../devices/wio-tracker-l2/targets/target.json) | `config_demo`, `wifi_scan` | 2 |
| [esp-idf/xiao-s3-147](../../devices/xiao-s3-147/targets/target.json) | `button_hello`, `display_hello`, `mic_level` | 3 |

The Target, example and exact variant identify a build case. Each profile
also binds the fixed project inputs, compiler, SDK, CLI and host. Examples
with the same name on different boards have different [native compositions](native-compositions.md).
Use the [Device entry](../../devices/AGENTS.md) to check hardware limits.
Selecting a [build variant](hardware-variants.md) leaves panel identification
and physical revision compatibility unverified.

## Start from an offline kit

Use a fresh writable copy of [Kit v2](#create-a-local-kit) for your OS and
architecture. Keep an untouched copy for recovery. If you received an outer
archive, verify it against a separately trusted digest before extracting it.
Set `KIT_SHA256` to the independently trusted SHA-256 of **`kit.json`**.
Before running any bundled code, use a trusted hash utility to check
`kit.json` against that pin and the executable against `cli_sha256` in the
verified catalog. On macOS, run `shasum -a 256 kit.json codecraft` in
the kit root to print both digests. Stop on any mismatch.

Run the bundled CLI from the kit root. These POSIX shell commands use an
all-board kit. On Windows the executable is `codecraft.exe`.

```sh
./codecraft lite kit list --kit . --sha256 "$KIT_SHA256"
./codecraft lite kit start --kit . --sha256 "$KIT_SHA256" \
  --profile sensecap-watcher--touch_read
```

`list` checks the catalog, host and CLI. Select exactly one profile by its
case-sensitive ID from `data.profiles`, or use `--target` and `--example` together.
With the second form, supply `--variant` for Indicator and omit it for
boards without variants. Kit selection has no implicit variant. For example,
the following command starts `sensecap-indicator--dx--touch_read` in its
own project, leaving the Watcher project alone.

```sh
./codecraft lite kit start --kit . --sha256 "$KIT_SHA256" \
  --target esp-idf/sensecap-indicator --example touch_read --variant dx
```

On first use, `start` verifies the original project lock, plans and applies
the local package, binds Lite and checks the application BIN against the
profile's reference. You can start a delta profile first. Setup reads a
verified installed base or temporarily unpacks the base archive without
changing the base project. Check `data.profile`, `data.target`, `data.example`,
`data.variant`, `data.results[0].status`, `data.bin` and `data.image.sha256`.

For the updated CLI, setup can also select a profile directly from a pristine
project lock without running an initial build. Use a fresh working kit from
the previous verification step. The following example uses a Sticky profile
in an all-board kit. Check the ID with `list` and use the actual directory.

```sh
KIT="$PWD"
APP="$KIT/examples/reterminal-sticky--epd_hello"
"$KIT/codecraft" setup --project "$APP" --auto --kit "$KIT" --sha256 "$KIT_SHA256"
"$KIT/codecraft" verify-project "$APP"
```

This operation requires a local kit with the exact application inputs and
CLI. A kit pin covers `kit.json`. Do not substitute the ZIP or archive pin.
On a bound Lite project, omit both kit arguments to verify an existing
installation. A source-only checkout can restore a missing SDK with the
original matching kit and pin. Inspect `data.restored`, `data.cache_hit`,
`data.installed_bytes` and `data.timings_ms.total`. Local setup has
`data.download_bytes` equal to zero. Record the transfer separately.
For a requested build and factory image, continue with
`"$KIT/codecraft" build-project "$APP" --firmware factory`.

### Edit and rebuild

Edit the [selected application's sources](application-workflow.md#build-and-switch).
For Watcher in the all-board kit the entry point is
`examples/sensecap-watcher--touch_read/devices/sensecap-watcher/targets/examples/touch_read/main/main.c`.
Review the change, then relock and rebuild that project offline.

```sh
APP=examples/sensecap-watcher--touch_read
./codecraft lock-project "$APP"
./codecraft build-project "$APP"
```

Repeat `start` with a different profile to switch boards, examples or
variants. Each profile keeps its own sources, lock, installed package and
build receipt under `examples/<profile>/`. Returning to a profile keeps its
matching Lite selection and requires you to relock reviewed edits yourself.
In a single-board kit without variants the ID can be just `touch_read`.
Always use the actual ID from `list` in the project path.

## Set up a standalone archive in three steps

Open an exported project containing `project.yaml` and `codecraft.lock`.
Use a local archive for the same Target, example, variant, fixed sources,
configuration, CLI, host OS and architecture. Keep the archive outside the
application tree.
Set `ARCHIVE` to its path and `ARCHIVE_SHA256` to its independently trusted
digest, or use the [signed plan](#authenticate-an-archive) in step 1.
Setup reads local files without downloading a compiler or requiring an active
ESP-IDF installation.

If you are starting from source, see [Prepare a reference](#prepare-a-reference)
and [Move a package offline](#move-a-package-offline) for the producer steps.
For a new consumer export, apply the producer's reviewed settings and run
`codecraft lock-project .` once before planning.

### 1. Review the installation plan

```sh
codecraft verify-project .
codecraft setup --backend lite --plan --archive "$ARCHIVE" --sha256 "$ARCHIVE_SHA256"
```

Setup defaults to the current project. From elsewhere, give the project path
after `setup` in both steps. For a delta, add `--base "$BASE"` to the plan
with the matching installed base directory. Review `.codecraft/lite-plan.json`
for the host, Target, example, variant, archive and manifest digests, cache
and expiry.
Set `PLAN_SHA256` to the reviewed `data.plan_sha256`.

Both phases unpack a temporary copy, even on a cache hit. `peak_bytes`
estimates logical file sizes for setup. Allow for filesystem overhead.
`download_bytes` is zero because the archive is local. The package size
checks alone cannot certify first-install costs.

### 2. Install the reviewed package

```sh
codecraft setup --backend lite --apply --plan-sha256 "$PLAN_SHA256"
```

Apply within one hour. Keep the archive, base, lock and cache unchanged
until this command succeeds. Apply rechecks the package and consumes
the plan. Any changed inputs require a new plan. Setup keeps packages under
`.codecraft/lite-sdk/` and records the selection in `.codecraft/lite-install.json`.
It leaves project sources and the toolchain lock unchanged.

### 3. Lock Lite and build

```sh
codecraft lock-project . --toolchain --backend lite
codecraft build-project .
```

After reviewing an application edit, use
`codecraft lock-project .` followed by `codecraft build-project .`. A source-only
relock keeps the Lite selection. Inspect `data.backend`, the case and status
in `data.results[0]`, and the current BIN digest after each build.

### Storage and incremental builds

On macOS, setup can share storage for verified SDK files of at least 64 KiB
through copy-on-write clones. Each project keeps its own paths and can
operate without the shared store after installation. Use an owner-only
directory outside the project and its base, without symlinks. The default
is `$HOME/.codecraft/store`.
Override it with an absolute `CODECRAFT_LITE_STORE` path or set the variable
to an empty string to disable sharing. Cross-volume installs and filesystems
without cloning can require independent copies.

Inspect `.codecraft/lite-store.json` for `inserted_bytes`, `reused_bytes`
and `cloned_bytes`. A fresh `setup --auto` also reports these statistics in
`data.store` when available. These are logical byte counts.
Measure the filesystem separately for physical savings.
The store is separate from the [registry cache](lite-distribution.md#cache-and-recovery)
and from compiled objects. Do not delete a registry cache as a way of
resetting a generation floor.

In a multi-file application, edit a single translation unit and compare
its [object cache counters](application-workflow.md#esp-idf-incremental-builds-and-agent-diagnostics)
with the next build after changing a shared header. Keep unchanged BIN
hits, recompiled files and complete builds separate in benchmark reports.

## Switch backends and recover

Retain `devices/<board>/targets/examples/<example>/main/main.c`. Add
application files directly alongside it using the
[portable file rules](application-workflow.md#build-and-switch). Compile
`.cpp` helpers only with a [C++ capture](#prepare-a-reference). Use
headers and symbols available in the captured composition. Adding a local
header cannot make an uncaptured component available. Use Full for new
components, changes to the BSP, dependency graph, compiler flags, RTTI,
exceptions, LTO, SDK configuration, partitions or image layout.

To switch a standalone project to full, activate the declared ESP-IDF
environment, register additional application source files explicitly in
the private example's `main/CMakeLists.txt`, and review sources and tools.
Then run these commands from
the export root. For a kit, work in a separate export if you want to keep
the original profile ready for `start`.

```sh
codecraft lock-project . --toolchain --backend full
codecraft build-project .
```

Follow [factory image delivery](firmware-images.md) with the matching
backend. Starting a Lite build invalidates
the previous build receipts in that project, including the full receipt.
To switch back, use [standalone setup](#set-up-a-standalone-archive-in-three-steps)
with a matching package. If the fixed inputs changed, make a new full build
and capture a new profile where supported. There is no automatic fallback.

| Symptom | Recovery |
| --- | --- |
| Wrong case or selection | Use `list` and select the exact entry. To change an Indicator assembly, start its separate profile or export it with the matching variant. Preserve the original lock and import history. |
| Interrupted setup | Retry the same kit `start` for a matching interrupted setup. For a standalone archive, re-plan and review the new digest after expiry or any change. A different toolchain selection requires an explicit switch. |
| Edited source or compile failure | Review and correct the affected files under `main/`, relock and rebuild. Discard any previous BIN as evidence for this attempt. Require a successful current receipt and matching digest. |
| Unexpected hash, missing base or damaged cache | Stop and preserve the failure. Restore a fresh verified kit or reinstall a matching archive and its exact base in a fresh export. Reapply reviewed source edits after verifying the original. |
| Old kit, manifest or CLI | Keep v1 kits and archives with their original verified CLI. This CLI requires capture manifest v2 and reads only Kit v2 catalogs. Re-export, rebuild and recapture with one reviewed CLI to migrate. Regenerate archives, pins and any signed indexes. |

## Prepare a reference

Check `codecraft setup --help`, `codecraft lite --help` and
`codecraft lite kit start --help` with the [CLI built from this source](rust-cli.md).
Compiling that CLI also needs a C compiler for Zstandard. Use the same
reviewed binary for export, lock, build, capture, kit creation and replay.
The lock binds its digest, so even another build with the same CLI version
can differ.

The producer needs the Target's ESP-IDF 6.0.2 environment and Xtensa
`esp-15.2.0_20251204` compiler. Record the actual SDK revision, including
tracked local changes. From the reference checkout, select a case and
create a private export. This example uses Watcher.

```sh
codecraft discover --platform esp-idf
codecraft context --target esp-idf/sensecap-watcher --example touch_read --task build
codecraft doctor --target esp-idf/sensecap-watcher
codecraft new --target esp-idf/sensecap-watcher --example touch_read --output projects/watcher-touch
codecraft verify-project projects/watcher-touch
```

For Indicator, use `--target esp-idf/sensecap-indicator` and choose
`--variant dx` or `--variant gx` explicitly on both `context` and `new`.
Use separate directories for each case, including its producer and consumer.
Use the same selection for the two exports.

In the Watcher export, review and append the following settings to
`devices/sensecap-watcher/targets/examples/touch_read/sdkconfig.defaults`
before the first build. A fixed application version avoids differences
between directories. Apply exactly the same changes to the consumer export.

```ini
CONFIG_APP_REPRODUCIBLE_BUILD=y
CONFIG_APP_PROJECT_VER_FROM_CONFIG=y
CONFIG_APP_PROJECT_VER="watcher-m0"
```

Record the actual SDK state, compiler, BSP, resolved dependencies, effective
configuration and linker inputs for each example. Matching `sdkconfig.defaults`
alone cannot establish that two examples share a profile. After reviewing
the inputs, lock the toolchain, build the reference and capture the successful
build into a new package directory.

```sh
codecraft lock-project projects/watcher-touch --toolchain --backend full
IDF_CCACHE_ENABLE=0 codecraft build-project projects/watcher-touch
mkdir -p .codecraft
codecraft lite capture projects/watcher-touch --output .codecraft/watcher-package
```

For C++ helpers, set `CODECRAFT_LITE_CXX=1` on the producer's
`codecraft lite capture` command. Set it for every profile sharing that
compiler in a kit. Leave it unset for a smaller C-only package. A C++
capture includes `cc1plus` and standard C++ headers. It retains the C entry
point and uses a fixed C++ recipe without RTTI or exceptions. Test helper
compilation and linkage on the consumer before claiming C++ support.
The flag cannot add C++ tools to an existing consumer package.

Retain the capture result's `data.sha256` as the trusted **manifest digest**.
The package's `manifest.json` schema 2 requires `target`, `example` and
`variant`, including an explicit `null` when the board has no variants.
Only capture reviewed projects and tools. Packages contain executable code.
Capture requires a current successful full receipt for this Target, example
and variant. It checks the project's native composition and uses the SDK's
Python tools to check the linker script. The
[ldgen check](../../platforms/esp-idf/lite/ldgen.rs) accepts a known
generator revision, rejects mappings specific to the application archive
and compares regenerated output without that archive to the original. This
permits a consumer to rebuild the application archive with supported
additional sources while keeping the captured component graph fixed.
Capture also performs a trial replay from the staged files and checks the
resulting ELF and application BIN hashes against the full build.

The [image checks](../../platforms/esp-idf/lite/binary.rs) require an
unsigned, unencrypted ESP32-S3 application in a single factory partition.
The native `elf2image` recipe, generated configuration, flasher metadata,
bootloader and partition table must agree. The parser accepts configured
sizes of `8MB`, `16MB` and `32MB`, and frequencies of 20, 40 and 80 MHz.
The supported ESP-IDF 6.0.2 DIO and QIO selections both produce `dio` in
the image recipe. Keep the native settings intact. The [offline encoder](../../platforms/esp-idf/lite/convert.rs)
checks the ELF layout and partition bounds. These software checks leave
physical flash capacity unverified. If capture or replay rejects the
image, investigate the native inputs with the full backend.

## Create a local kit

Use the [comparison suite](#software-checks) to prepare `INPUT` or assemble
it from 1–64 distinct profiles. Use the same host, CLI, toolchain record
and compiler files across the kit. Name each `$INPUT/<profile>/` using
`<board>--<example>` or `<board>--<variant>--<example>`. Only a kit for
one Target without variants also accepts bare example IDs. Include just
two directories per profile.

- `package/` holds the [captured SDK tree](#prepare-a-reference) for that example.
- `project/` holds a separate `codecraft new` export matching the captured
  source and reviewed settings. After any settings changes, run
  `codecraft lock-project .` inside that export. Leave the toolchain unselected.

Choose a base ID present in the input. For example, the all-board matrix
uses `sensecap-watcher--touch_read`. Set `KIT` to a new directory outside
`INPUT` with an existing parent.

```sh
codecraft lite kit create --input "$INPUT" --base sensecap-watcher--touch_read --output "$KIT"
```

Keep `data.kit_sha256` separately for [first use](#start-from-an-offline-kit).
The directory contains the CLI, `kit.json`, locked applications under
`examples/<profile>/` and archives under `packages/<profile>.ccl`. The base
is a full archive. Every other profile is a one-hop delta against its
verified tree. The base supplies identical files for compression across
boards. Each profile retains its own build settings and reference image.

In `kit.json` schema 2, the top-level `target` is the common Target ID or
`null` for a mixed kit. Each entry records `target`, `example` and `variant`
explicitly, using `null` for a board without variants. It also records the
archive, manifest, reconstructed tree, original lock and reference BIN
digests. Creation checks the packed files by reconstructing them locally.
It does not run the consumer build or publish the kit.

To deliver a smaller independent kit from a pristine multi-board kit,
[select a board or profile](lite-distribution.md#select-a-board-or-profile)
before creating its ZIP.

## Direct replay without project setup

Use a separate consumer export from the same source and a shell without
the activated SDK. Keep the host OS and architecture matched to the package.
Create this export once.

```sh
codecraft new --target esp-idf/sensecap-watcher --example touch_read --output projects/watcher-edit
```

Apply the same reviewed settings as above to the new export. Set
`MANIFEST_SHA256` from the trusted capture result. Run these two commands
after preparing the export and again after each reviewed application change.

```sh
codecraft lock-project projects/watcher-edit
codecraft lite build projects/watcher-edit --package .codecraft/watcher-package \
  --sha256 "$MANIFEST_SHA256"
```

Inspect `data.bin` for the absolute path to the application BIN,
`data.image.sha256` for its digest and `data.cache_hit` for reuse.
The receipt at `.codecraft/lite-receipt.json` inside the export includes
`duration_ms` for this CLI build and `timings_ms` for executed stages.
Source review and the separate lock command fall outside that duration.
Compare the output with the native build for the **same source**. Keep a
separate record for each attempt. A failed build invalidates the comparison.
The same [source limits and recovery steps](#switch-backends-and-recover)
apply to direct replay. For a factory bundle use installed project tools
and `build-project` with the locked Lite selection.

## Move a package offline

Use fresh output paths outside the package tree with existing parent directories.
Set `TREE` to the capture directory, `ARCHIVE` to a new file and `DEST` to a
new installation directory.
Use the trusted **archive digest** from the pack result's `data.sha256`
or a verified index for `ARCHIVE_SHA256`. Keep the **manifest digest** for
`lite build`, using the installed directory as its `--package` argument.

```sh
codecraft lite pack --input "$TREE" --output "$ARCHIVE"
codecraft lite install --input "$ARCHIVE" --output "$DEST" --sha256 "$ARCHIVE_SHA256"
```

For a one-hop delta, add `--base "$BASE"` to **both** commands. Use the
same installed base tree, identified by `base_sha256`, at each end.
The delta uses a bounded Zstandard reference prefix and can reuse identical
files of at least 4 KiB at matching paths. Compare actual archive sizes.
Keep a full bundle for machines without that base. Verify the reconstructed
`tree_sha256` against the original full tree. Treat a digest mismatch as
a failure and keep the previous installation intact.

Use `archive_bytes` and `installed_bytes` for the archive and uncompressed
file contents. In `pack` and `install` results, `reuse_bytes` counts logical
bytes supplied by identical base files. It is zero for a full archive and
excludes Zstandard prefix compression. File cloning depends on filesystem
support and may fall back to copying. Measure transfer and disk savings
independently.

Include every required package, the CLI, project inputs, metadata and helpers
in first-install totals.
Each bundle accepts up to 1 GiB of content, 65,536 entries, 256 MiB per
file and 1,024 bytes per portable relative path. Use regular files, avoid
links, reserved Windows names and names differing only by case, and retain
executable permissions on Unix.

### Authenticate an archive

Use an independently trusted archive digest for a private local experiment.
For distribution, review redistribution rights, license notices and provenance
before signing. Keep private keys outside source trees and packages.
Create a separate index of at most 16 KiB for each archive. Replace the
placeholders with 64-character lowercase SHA-256 digests from the reviewed
pack and capture results and select the actual host and profile.

```json
{
  "schema_version": 1,
  "channel": "preview",
  "generation": 1,
  "platform": "esp-idf",
  "host": "aarch64-macos",
  "profile": "touch_read",
  "sha256": "<archive digest>",
  "manifest_sha256": "<capture manifest digest>"
}
```

The standalone signed index keeps schema 1. Its `profile` field holds the
example name, such as `touch_read`. Signed setup requires `manifest_sha256`,
which binds the exact Target, example and variant in the v2 manifest.
For a delta, also include the packed base tree digest in `base_sha256`.
Standalone `verify-index` also accepts an index without `manifest_sha256`.
Sign the exact index bytes with an existing raw 32-byte Ed25519 seed file
outside Git repositories, with Unix permissions 0400 or 0600. The detached
64-byte signature covers the domain prefix `codecraft-lite-index-v1\0` and the original
JSON bytes. Reformatting the JSON requires a new signature.

```sh
codecraft lite sign --index "$INDEX" --key "$SEED_FILE" --output "$SIGNATURE"
codecraft lite verify-index --index "$INDEX" --signature "$SIGNATURE" \
  --public-key "$PUBLIC_KEY_HEX" --min-generation "$FLOOR"
```

Pin the 64-character lowercase hex public key, intended channel and minimum
accepted generation independently of the downloaded files. The operator
maintains a positive, monotonic generation floor per release stream.

For signed setup, replace the plan command in [step 1](#1-review-the-installation-plan)
with the command below. Supply all five authentication flags together, omit
`--sha256` and add `--base "$BASE"` for a delta.

```sh
codecraft setup --backend lite --plan --archive "$ARCHIVE" \
  --index "$INDEX" --signature "$SIGNATURE" --public-key "$PUBLIC_KEY_HEX" \
  --channel "$CHANNEL" --min-generation "$FLOOR"
```

Setup verifies the signature, channel and generation, then matches platform,
host, profile, archive, manifest and optional base to the installation.
Review `auth` and `signed_index` in the plan. Keep the index and signature
files available for [step 2](#2-install-the-reviewed-package). Apply rechecks
the signed index using the plan's trust settings, even on a cache hit.

For standalone `verify-index`, check the channel, platform, host, profile
and base yourself before using `data.sha256` for `lite install`. Direct
replay requires a signed or independently pinned manifest digest. Stop on
any disagreement. Signing the index leaves firmware unsigned and grants
no publication authority.

## Acceptance criteria

These are acceptance targets. Record results separately by host, Target,
example, variant, configuration and toolchain. Preserve failures and skipped
attempts. Any incorrect binary, acceptance of a mismatched package, stale
success receipt or data corruption blocks release even when timing and size
targets are met.

### Watcher reference and performance

| Stage | Required comparison or measurement |
| --- | --- |
| M0 reference | Build `touch_read` and `display_color_bars` twice in separate clean exports with ESP-IDF 6.0.2 and Xtensa GCC 15.2. Record paths, version strings, build times and hashes. Investigate timestamp and path differences before comparing outputs. |
| M1 native replay | Isolate the producer SDK. Compare the full and Lite application BIN byte for byte, first with the original source and again with an observable change to `main.c`. Verify the edit changes the image. Check entry point, segments and partition bounds. |
| M2 first install | Verify full and delta installs, cold download ≤150 MB, resident size ≤750 MiB, P95 ≤60 seconds to verified installation at 50 Mbps and successful offline rebuild. |
| M3 iteration | With tools installed, require P95 ≤5 seconds for first build, ≤0.5 seconds for an unchanged build and ≤2 seconds for a single-file edit. Introduce a compile failure, check that no earlier output is accepted and verify recovery after correction. |
| M4 device | Measure visible feedback P95 ≤50 ms, sustained full-screen refresh ≥30 FPS for 60 seconds, application BIN ≤320 KiB and 30 minutes of mixed load without reset. |
| M5 coverage | Repeat per Watcher example on macOS arm64, Linux x64 and Windows x64. Validate combined peripheral workloads separately. An isolated build covers only its selected host and composition. |

### ESP32-S3 coverage and local delivery

| Stage | Required comparison or check |
| --- | --- |
| M6 ESP32-S3 profiles | Use the exported ESP-IDF 6.0.2 Target and lock to select the build, verify the native composition, and reject mismatched tools or fixed inputs. Compare the original and edited application BINs against their respective full builds. |
| M7 reTerminal E1001 and E1002 | Compare all four examples on each board independently. Reject substituting another board's package even when the example names match. |
| M8 Image settings and remaining boards | Cover the three configured flash sizes, both `wifi_scan` cases, and all examples for reSpeaker Lite, reTerminal Sticky, Wio Tracker L2 and `xiao-s3-147`. Reject inconsistent image inputs and partition overflow. |
| M9 Indicator variants | Compare all three examples for each of `gx` and `dx`. Check variant identity through export, configuration, capture, setup, lock, replay, cache and receipt. Reject mismatched selections. |
| M10 Kit v2 | Build a mixed kit. Check both selection forms, delta-first installation, reuse of an installed base and independent edits. Reject a wrong CLI, digest, lock or case. |
| M11 Local delivery | Account for all 33 cases on the selected native host. Check the kit on a private copy, then verify the actual ZIP after extraction. Record any resumed cases separately. |

The M2–M4 measurements below apply to Watcher. A multi-board comparison
alone supplies no installation time, iteration latency or hardware results.

### Performance measurements

Interleave full IDF, full IDF with ccache and Lite on the same machine. Hold
network latency, bandwidth and concurrency constant. Use at least 20 cold
runs and 50 warm edits per path. Follow the [cache controls](application-workflow.md#esp-idf-incremental-builds-and-agent-diagnostics)
for the native baselines. Measure from the end of source review through
relocking and a verified current receipt. Keep complete elapsed times separate
from per-stage durations. Record transfer bytes, installed bytes, peak staging
space, application size and runtime memory independently.

### M2 first-use benchmark

The optional [first-use test](../../tests/tools/cli/lite_install.rs) starts
each run in an empty directory. Use a locked export, a full archive and
the two distinct digests from `pack` and `capture`. Run from the reference
checkout with the same release CLI used to lock the export, and choose a
new absolute output path.

```sh
CODECRAFT_INSTALL_PROJECT="$PWD/projects/watcher-touch" \
CODECRAFT_INSTALL_ARCHIVE="$ARCHIVE" \
CODECRAFT_INSTALL_SHA256="$ARCHIVE_SHA256" \
CODECRAFT_INSTALL_MANIFEST_SHA256="$MANIFEST_SHA256" \
CODECRAFT_INSTALL_OUTPUT="$PWD/.codecraft/watcher-install.json" \
cargo test --locked --release --package codecraft --test lite_install -- --ignored --nocapture
codecraft lite report --input .codecraft/watcher-install.json
```

Each of the 20 default trials paces local copies of the CLI, locked project
and full archive at 50 Mbps. The timer includes plan, apply, backend selection, removal
of the copied archive and the first verified `build-project`. The test forces
a second build outside that interval and checks for an identical BIN.
On Unix, the resident estimate sums the larger of logical and allocated bytes
per entry, including the package, CLI, project, receipts and BIN. Other hosts
leave this measurement open. Use `CODECRAFT_INSTALL_COUNT=1` for a smoke
test only. This local transfer model omits network overhead, plan review,
an OS cache flush and network isolation. Measure real first use separately.

### M3 iteration benchmark

The [iteration benchmark](../../tests/tools/cli/lite_bench.rs) copies locked
sources from the producer into fresh application directories. Use the release
CLI built by the same Cargo profile when creating and locking the producer.
Supply absolute paths and a new output file. Export `CODECRAFT_BENCH_CONTROLS=1`
with the SDK and ccache active to include both full IDF comparisons. The
default runs only Lite. Installed packages and OS file caches remain in place.

```sh
CODECRAFT_BENCH_PROJECT="$PWD/projects/watcher-touch" \
CODECRAFT_BENCH_PACKAGE="$PWD/.codecraft/watcher-package" \
CODECRAFT_BENCH_SHA256="$MANIFEST_SHA256" \
CODECRAFT_BENCH_OUTPUT="$PWD/.codecraft/watcher-iterations.json" \
cargo test --locked --release --package codecraft --test lite_bench -- --ignored --nocapture
codecraft lite report --input .codecraft/watcher-iterations.json
```

### Evaluate measurements

Run `codecraft lite report --input "$SAMPLES"` with one JSON file per host
and profile. This synthetic example demonstrates an incomplete run.

```json
{
  "schema_version": 1,
  "host": "aarch64-macos",
  "profile": "touch_read",
  "lite": {
    "cold": [{"status": "not_run"}],
    "edit": [{"status": "failed"}]
  }
}
```

- `lite`, `full` and `ccache` accept `cold`, `edit`, `unchanged` and `recovery`
  sample arrays. Include at least one unchanged and one recovery sample.
  The two full-IDF groups are controls.
- `install` takes `download_bytes`, `resident_bytes`, `bandwidth_mbps`,
  `offline_rebuild` and a `cold` sample array of at least 20 fresh installs.
- `device` takes `revision`, `environment`, `touch` samples, `missed`,
  `false_touches`, `fps_by_second`, `app_bytes`, `stress_seconds` and `resets`.

Use `passed`, `failed`, `skipped`, `not_run` or `not_supported` for each attempt.
Successful samples require a positive `duration_ms`. Report nearest-rank P50, P95 and
maximum over successes alongside failure counts. Inspect `m2`, `m3` and `m4`
individually. A successful command means the report was generated. Missing
samples cannot establish a pass, and the report cannot certify physical evidence.

### Device measurements and recovery

The following diagnostic procedure requires a separately instrumented
Watcher test application. The reference `touch_read` example does not emit
DMA frame counts or provide the visual tap and drag tests described here.
To inspect a sanitized log from one instrumented run, set `LOG` to a regular
UTF-8 file of at most 8 MiB.

```sh
codecraft lite diagnostics --input "$LOG"
```

Inspect `seconds_observed`, per-second DMA frame counts in `fps_by_second`,
`sample_to_submit_p95_us`, `sample_to_dma_p95_us`, memory minima and touch errors.
Missing seconds leave the 60-second result incomplete. A `passed` status
means parsing succeeded. Visible latency and device verification remain
`not_run` and require independent observation.

Follow the [Watcher acceptance procedure](../../devices/sensecap-watcher/AGENTS.md#physical-acceptance).
Confirm the board, actual revision, port, power source, recovery procedure
and explicit write authorization for this session. Record the build digest,
measurement equipment, environment and original sanitized logs. Device
writes can affect stored data. Full-chip erase requires a separate request.

1. Check the color bars for ordering, orientation and corruption. Run
   the instrumented touch application separately. Count completed full-screen frames for each of
   60 consecutive seconds during the initial scan. Require at least 30
   completed frames in each second. Exclude partial updates. The six
   `full seconds` log lines contain ten DMA frame counts each. Check visible
   refresh independently. An average FPS can hide a slow interval.
2. Collect at least 200 physical taps and measure contact to visible feedback
   with synchronized optical instrumentation or high-speed video. Check
   that tapping changes the cursor color, dragging moves it and releasing
   leaves a ring. Record missed and false touches, display errors and the
   measurement resolution.
   The report requires zero missed and zero false touches.
   The logged `sample_to_submit_us` and `sample_to_dma_us` are diagnostic only.
3. During the mixed workload, record memory minima, largest free block,
   task stack margins, temperature trend, resets and transfer errors. Apply
   the documented recovery procedure and record the actual result.

Keep observations and source-bound evidence under their [test owner](../../tests/AGENTS.md).
An unknown revision or missing write authorization leaves physical work pending.

## Software checks

Select checks from the [actual change](../../AGENTS.md#required-validation-and-delivery).
For Lite implementation changes, run the affected [host tests](testing.md)
and static validation before any required native checks. For example, the
following host tests cover CLI behavior, archive handling and image conversion.

```sh
cargo test --locked --package codecraft --test lite --test lite_bundle --test lite_convert
codecraft validate --static
```

For native changes, validate each affected Target and include `--projects`
when export contents or native build behavior change. A Watcher example is
`codecraft validate --target esp-idf/sensecap-watcher --projects`. A complete
Indicator Target check covers both variants. The optional
[Lite comparison suite](../../tests/tools/cli/lite_matrix.rs) exercises a
separate application workflow and requires the declared producer SDK.

### Compare full and Lite builds

From the reference checkout with ESP-IDF active, run the following command
for all eligible ESP-IDF cases. Leave other `CODECRAFT_LITE_*` variables unset for a
fresh, temporary run.

```sh
CODECRAFT_LITE_TARGET=all \
cargo test --locked --release --package codecraft --test lite_matrix -- --ignored --nocapture
```

The suite reads `lite candidates` and `context`, expands every declared variant
and exports independent producer and consumer projects. For each fresh case
it compares the original application BIN, checks an unchanged replay, then
makes an observable edit in both exports. The edited full BIN must contain
the new marker and match the edited Lite BIN. Complete runs also create a
kit and exercise the bundled CLI on a private copy, including a delta before
its base, repeated starts, a relocked edit and an unchanged `build-project`.
The consumer environment clears ambient SDK and compiler paths. Verify
network isolation independently.

| Selection | Scope |
| --- | --- |
| No filters | Watcher only, eight bare IDs, `touch_read` as the kit base. |
| `CODECRAFT_LITE_TARGET=all` | All eligible ESP-IDF cases, qualified IDs, `sensecap-watcher--touch_read` as the kit base. |
| `CODECRAFT_LITE_TARGET=esp-idf/<board>` | One board with qualified IDs, including both variants for Indicator. |
| `CODECRAFT_LITE_EXAMPLE=<example>` | Exact example name within the selected Targets. The default Target remains Watcher. |
| `CODECRAFT_LITE_VARIANT=dx` or `gx` | Exact variant within the selected Targets. Omit this filter to compare both Indicator variants. |

An explicit board selection creates a [single-board kit](lite-distribution.md#produce-a-kit)
when `CODECRAFT_LITE_KIT_OUTPUT` is set. Without an output path it compares
the board's cases only. Example and variant filters exclude kit creation.
For example, to compare just one Indicator case, use the following selection.

```sh
CODECRAFT_LITE_TARGET=esp-idf/sensecap-indicator \
CODECRAFT_LITE_EXAMPLE=touch_read CODECRAFT_LITE_VARIANT=dx \
cargo test --locked --release --package codecraft --test lite_matrix -- --ignored --nocapture
```

### Retain or resume a matrix

Use absolute paths outside the checkout. Set `INPUT` to an existing, empty,
trusted directory and `KIT` to a new path outside `INPUT` with an existing
parent. Omit either retention variable if you only need the other output.

```sh
CODECRAFT_LITE_TARGET=all \
CODECRAFT_LITE_KIT_INPUT="$INPUT" CODECRAFT_LITE_KIT_OUTPUT="$KIT" \
cargo test --locked --release --package codecraft --test lite_matrix -- --ignored --nocapture
```

- `CODECRAFT_LITE_KIT_INPUT` keeps each original locked `project/` and
  captured `package/` for [kit creation](#create-a-local-kit). Filtered
  runs can add distinct, previously absent profile directories.
- An unfiltered `CODECRAFT_LITE_TARGET=all` run or a single-board kit run
  can resume trusted, qualified pairs from the same CLI, toolchain and
  source selections. A board kit can reuse a shared all-board input.
  All directory names must be declared qualified profiles. Only the
  selected board's pairs are verified and included.
  Keep each private `<profile>/project/.codecraft/lite-matrix.json`
  checkpoint with its pair. The kit excludes the checkpoint. Investigate
  any incomplete or mismatched inputs and use a fresh directory to repeat
  the comparison. Default Watcher runs require an empty input.
- `CODECRAFT_LITE_KIT_OUTPUT` keeps the pristine kit for a complete
  default Watcher, single-board or all-target run. Use a new path for
  each attempt.
- `CODECRAFT_LITE_KEEP` retains the producer, package and consumer for
  exactly one fresh case. Give it a new absolute path outside `INPUT`.

Inspect the test result, each comparison and the final kit summary.
For the current all-board matrix expect `ESP-IDF kit passed: profiles=33`
and a `kit_sha256`. An explicit board run with retained output reports
`esp-idf/<board> kit passed: profiles=N` and its own `kit_sha256`.
A `resumed` line means the suite rechecked saved
inputs and used an earlier full build. Report those separately from fresh
compilations. A retained directory alone cannot establish a passing run.

### Verify a local ZIP

Set `KIT_SHA256` to the successful kit's catalog digest. Use the same
release CLI as the producer. Archive the pristine kit without producer
inputs, caches, logs or private keys. On macOS set `ZIP` to a new absolute
`.zip` path outside the kit and `CHECK` to a new extraction directory.

```sh
codecraft lite kit check --kit "$KIT" --sha256 "$KIT_SHA256"
codecraft lite kit zip --kit "$KIT" --sha256 "$KIT_SHA256" --output "$ZIP"
shasum -a 256 "$ZIP"
unzip -t "$ZIP"
unzip "$ZIP" -d "$CHECK"
codecraft lite kit check --kit "$CHECK" --sha256 "$KIT_SHA256"
```

Record the ZIP digest separately from the catalog digest. Verify the
[extracted kit](#start-from-an-offline-kit) using the original catalog pin.
Repeat the list and build checks for every intended profile with the
extracted CLI, starting with a delta if present. Compare each initial BIN
against the reference and confirm that a second build reuses the same
image. Preserve any failures and the exact scope tested. ZIP integrity, offline builds,
performance and physical verification are separate results.

The manual [Watcher Lite native comparisons workflow](../../.github/workflows/watcher-lite.yml)
targets the default Watcher selection on three hosts. Each job captures
its own packages. Check the individual job results before making any host
compatibility claim. The workflow performs no publication, device tests
or first-install benchmark.
