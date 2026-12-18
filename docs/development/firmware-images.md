# Firmware image delivery

Firmware merging is an optional post-build Platform operation. Device owns
sourced hardware facts; Target declares image support; Platform owns native
layout parsing, merging and verification; tools/cli owns orchestration
and provenance. Cloud Capabilities are unchanged.

## Scope

CodeCraft supports unsigned, unencrypted ESP-IDF factory BIN images.
Addresses and Flash settings come from native build metadata, with partition
and chip checks. Source packaging retains its existing meaning. Merge never
builds, flashes, uploads or changes a project lock.

Arduino image support, other output formats, signed/encrypted images and OTA
packages are separate follow-up work. Linux MCU image merging is unsupported.
Report any skipped or unsupported operation separately from successful
delivery. A layout, integrity or provenance error blocks the image.

| Build selection | Inputs and tools for delivery |
| --- | --- |
| Full | Keep the matching ESP-IDF environment active. The producer's native tools interpret the bootloader, partition table and flasher settings. |
| Lite | Use the matching updated CLI and the installed ESP32-S3 profile. The CLI reads the captured bootloader, partition table and native flasher settings and combines them with the current project application BIN. Plan, merge and verification run offline without Python, ESP-IDF or esptool on the consumer. |

Lite supports one factory app partition and three image inputs. The captured
partition table must have a valid MD5, and the chip, flash parameters,
segment bounds and factory offset must match. Extra image inputs, encrypted
partitions and signed images fall outside this path. An incompatible profile
or stale receipt stops delivery. Do not mix artifacts from different
profiles or retry a trust failure through Full.

## Implementation TODO

- [x] Bind each successful native build to source/lock identity, selected
  example/variant, actual tools, configuration and firmware input hashes.
  Invalidate the previous receipt before a new build attempt.
- [x] Implement ESP-IDF native layout discovery and factory BIN merging using
  the activated toolchain's esptool. Validate partitions, capacity, chip,
  security mode, overlaps and all native flash inputs.
- [x] Add public `firmware plan`, `firmware merge` and `firmware verify`
  operations, with immutable input snapshots, drift rejection and publication
  that never replaces an existing output.
- [x] Export the complete pipeline with independent applications and verify
  both repository and project builds use the same artifact contract.
- [x] Replace the board-local merge entry with the Platform operation, update
  references and Skills, and retain no compatibility forwarding entry.
- [x] Cover stale/failed builds, input/configuration drift, wrong selections,
  invalid layouts, unsupported profiles, missing tools and partial outputs
  with host tests under tests/ grouped by source owner.
- [x] Run the complete software gate and real merge/verify checks for every
  ESP-IDF Target, including Indicator DX/GX and clean exported applications.

## Deferred TODO

- [ ] Establish sourced Arduino bootloader/application layouts per Target
  before enabling firmware merge for those Targets.
- [ ] Add HEX/UF2 only with native-tool and output-verifier coverage.
- [ ] Specify signing, encryption and OTA contracts separately before enabling
  those image types.

## Acceptance

Identical inputs and tools produce identical image bytes. A failed build or
changed source, configuration, binary, variant or tool must not reuse a prior
successful plan. Outputs include a versioned manifest with hashes, Flash write
address/ranges, fill policy and build provenance. Image validation does not
establish physical verification or preservation of existing device data.

Factory images include padding between segments. Their write range can cover
data partitions even when no input file populated those partitions. Consumers
must use the declared factory purpose and ranges, not treat the result as an
application-only update.

Native references: [ESP-IDF merge-bin](https://docs.espressif.com/projects/esp-idf/en/release-v6.0/esp32/api-guides/tools/idf-py.html#merge-binaries-merge-bin)
and [esptool](https://docs.espressif.com/projects/esptool/en/latest/esp32/esptool/basic-commands.html#merge-binaries-for-flashing-merge-bin).

## Commands

### Build and deliver a project in one command

Use this checkout's CLI and a compatible locked project. The published
`lite-macos-arm64-preview.1` kit predates Lite factory delivery. Keep older
kits paired with their original executable. For a new kit follow
[offline setup](application-workflow.md#install-from-a-kit-without-compiling)
before attempting a build. Check `codecraft build-project --help` for
`--firmware`.

Run from the application directory after reviewing and locking any changes.
The output directory must be new.

```sh
codecraft build-project . --firmware factory --output .codecraft/factory
codecraft firmware verify .codecraft/factory
```

Omit `--output` to let CodeCraft choose a fresh path under `.codecraft/`.
Require exit code zero, a passing build result and
`data.firmware.status` equal to `passed`. Use `data.firmware.path` for the
bundle and `data.firmware.sha256` for the complete BIN. A Lite build's
`data.bin` and `data.image.sha256` identify the application on its own.
Check `manifest.json` for the factory write range, chip, settings and
regions. Padding can overwrite NVS and PHY partitions.

### Plan, merge and verify individually

For a Full reference example, activate the Target's declared ESP-IDF environment.

```sh
codecraft validate --target esp-idf/sensecap-watcher --example battery_status
codecraft firmware plan --target esp-idf/sensecap-watcher --example battery_status --output .codecraft/plan.json
codecraft firmware merge --plan .codecraft/plan.json --output .codecraft/release
codecraft firmware verify .codecraft/release
```

For Indicator, pass --variant dx or --variant gx during build and planning.
Omitting the variant during planning selects the Target's declared build
default; it does not identify the physical panel.

An exported application with Full or installed Lite uses `codecraft build-project .`, followed
by `codecraft firmware plan --project . --output .codecraft/plan.json`.
The merge and verify commands are identical. Use new paths for the plan file
and release directory. Inside the project both must be under `.codecraft/`
to keep them out of source locks and source packages.

The release contains firmware.bin and manifest.json. The CLI stages and
verifies both files in a private sibling directory before publishing it
exclusively at the requested path. Existing outputs are never replaced.
Hashes detect drift and corruption. Unsigned manifests cannot establish
authenticity.

Verification uses the release manifest and image without network or device
access. Full bundles require the native ESP-IDF/esptool installation.
Use a catalog containing the release's Target, example and variant.
From an unrelated directory, supply the catalog explicitly with
`codecraft firmware verify --root "$APP" "$BUNDLE"`. Verification checks
the artifact's integrity and layout. Plan and merge additionally require
the current build, matching source lock, recorded tools and inputs. A
direct replay with an unbound package does not install a Lite project.

Configured capacity is checked against known Device Flash limits. If the
physical capacity is unresolved, the manifest preserves physical_flash.status
as unknown while validating the configured memory map. In particular,
reTerminal Sticky's physical Flash size remains unresolved; merging does not
resolve that hardware evidence gap.

Build and merge operations for the same Target are mutually exclusive. A forcefully
terminated process can leave an empty .codecraft/firmware/locks/ directory entry.
Confirm that its operation has stopped before removing that exact lock directory;
a retry never removes another operation's lock automatically.

## Verified software scope

The following historical Full results do not qualify the Lite path. For
Lite acceptance, compare each delivered segment and the entire factory BIN
against the producer's native merger using the **same** bootloader, table,
application and settings. Repeat after an edit and after a cache hit. Test
altered inputs and stale attempts, then verify a clean bundle with only
the consumer CLI and matching catalog. Report actual host and profile coverage.

The 2026-11-18 local validation covers the following source-bound builds and
clean exported projects. Target links point to retained build evidence.

| Target | Native cases | Clean exports | Factory BIN cases |
| --- | ---: | ---: | ---: |
| [arduino/grove-beginner-kit](../../tests/devices/grove-beginner-kit/records/build-f9b9a7031b82a688.json) | 11 | 1 | not_supported |
| [arduino/wio-terminal](../../tests/devices/wio-terminal/records/build-01791e9c19dd2c5a.json) | 10 | 1 | not_supported |
| [esp-idf/respeaker-lite](../../tests/devices/respeaker-lite/records/build-687e0fd905fc8b05.json) | 3 | 1 | 3 |
| [esp-idf/reterminal-e1001](../../tests/devices/reterminal-e1001/records/build-5a5c3548fba61876.json) | 4 | 1 | 4 |
| [esp-idf/reterminal-e1002](../../tests/devices/reterminal-e1002/records/build-d10dc4fc831572a3.json) | 4 | 1 | 4 |
| [esp-idf/reterminal-sticky](../../tests/devices/reterminal-sticky/records/build-4fa0d690fda2e025.json) | 3 | 1 | 3 |
| [esp-idf/sensecap-indicator](../../tests/devices/sensecap-indicator/records/build-98faf4538b384dd1.json) | 6 | 2 | 6 |
| [esp-idf/sensecap-watcher](../../tests/devices/sensecap-watcher/records/build-40a3d71c14c7e739.json) | 8 | 1 | 8 |
| [esp-idf/xiao-s3-147](../../tests/devices/xiao-s3-147/records/build-7cef4814981d0b9e.json) | 3 | 1 | 3 |
| [linux/reterminal](../../tests/devices/reterminal/records/build-1d9b38c8b391a8f5.json) | 5 | 1 | not_supported |

Every factory BIN case passed plan, merge and offline verification. Repeating
the merge with the same inputs and recorded tools produced identical image
SHA-256 values for all 31 cases. The eight ESP-IDF clean exports also ran these
commands through their own copied public CLI.

Tools: ESP-IDF v6.0.2-dirty (existing local SDK changes recorded in evidence),
Xtensa GCC 15.2.0, esptool 5.3.1 and Python 3.14.6; Arduino CLI 1.5.0 with AVR
1.8.8 and Seeeduino SAMD 1.8.6; Linux overlay checks used dtc 1.8.1. The initial
full gate could not find the isolated Arduino core/libraries; selecting the
existing tool directories and rerunning both complete Target/project checks
resolved all 23 not_run results. Raw initial and retry reports remain separate.

No device flashing, physical verification or live cloud API calls were performed.
Factory image verification does not resolve unknown board revisions or physical
Flash capacity. Deferred formats/platforms above remain unsupported.

Current ESP-IDF examples include an embedded application configuration declaration.
The release manifest exposes its field list and protocol identity. See the
[ESP-IDF application configuration contract](esp-application-configuration.md).
