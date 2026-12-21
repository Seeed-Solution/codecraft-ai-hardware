# ESP-IDF Lite distribution

Use a signed registry to create an application from one ESP32-S3 example.
The registry supplies a locked project and the matching build tools. It
lets you prepare an offline build without downloading a kit for every board.
For an air-gapped handoff with the CLI included, use a
[Kit v2 ZIP](watcher-lite.md#start-from-an-offline-kit).

Lite is experimental. Kits produced with the updated CLI support local
[application sources](application-workflow.md#build-and-switch) and
[factory images](firmware-images.md#build-and-deliver-a-project-in-one-command).
Earlier preview downloads retain their original scope. Full ESP-IDF remains
the default for `codecraft new`. Choose Full for a custom `--brief` or
`--skills`, changes to build settings or dependencies, or capabilities
missing from the profile. See [recovery](watcher-lite.md#switch-backends-and-recover).

## Create an application

Start with an independently verified `codecraft` binary for your host and
a [trusted configuration](#configure-trust). Check `codecraft new --help`
and `codecraft lite registry --help` for the commands below. The signed
index pins the exact CLI digest. Even a different build of the same version
can fail that check. The registry does not install a CLI.

These POSIX examples use Watcher `touch_read`. Run one command at a time
and stop on failure. For a local rehearsal, [produce a kit](#produce-a-kit)
and [prepare the registry](#stage-and-sign-locally) first. Otherwise set
`TRUST` to the path of the supplied configuration and `APP` to a new
directory under an existing private parent. Inside a reference checkout
use `projects/<name>`. You can also work outside a checkout.

```sh
codecraft lite registry list --config "$TRUST" --target esp-idf/sensecap-watcher
codecraft lite registry fetch --config "$TRUST" \
  --target esp-idf/sensecap-watcher --example touch_read
codecraft new --backend lite --lite-config "$TRUST" --offline \
  --target esp-idf/sensecap-watcher --example touch_read --output "$APP"
codecraft verify-project "$APP"
codecraft build-project "$APP"
```

1. Check the channel, generation and `data.profiles` from `list`. Select
   the exact Target, example and variant. For Indicator, pass `--variant dx`
   or `--variant gx` to both `fetch` and `new`. Omit it for Watcher.
2. `fetch` prepares a cache without creating an application. For immediate
   use, skip `fetch` and remove `--offline` from `new`. That command fetches
   missing content, checks the template and lock, installs the SDK and
   binds Lite. It leaves compilation to `build-project`. You can set
   `CODECRAFT_LITE_CONFIG` instead of passing `--lite-config` to `new`
   or `--config` to `list` and `fetch`. Explicit paths take precedence.
3. Before building, review the exported Device entry and project rules.
   The build runs the packaged tools. Trust the producer of that code
   before running it. After the build, confirm `data.backend` is `lite`,
   the requested case passed in `data.results[0]` and
   `data.image.sha256` matches the profile's
   `bin_sha256` on the first unmodified build.

On Windows, use a trusted `codecraft.exe` on PATH and an existing private
`C:\Lite` directory. Run each PowerShell command separately and stop on
a nonzero exit code.

```powershell
$Trust = 'C:\Lite\trust.json'
$App = 'C:\Lite\watcher-touch'
codecraft lite registry list --config $Trust --target esp-idf/sensecap-watcher
codecraft new --backend lite --lite-config $Trust --target esp-idf/sensecap-watcher --example touch_read --output $App
codecraft verify-project $App
codecraft build-project $App
```

After reviewing changes to
`devices/sensecap-watcher/targets/examples/touch_read/main/main.c` in the
export, run `codecraft lock-project .` then `codecraft build-project .` from
the application root. A source-only relock preserves Lite. These builds use
the project's installed tools without contacting the registry.

## Configure trust

Use separate directories for the registry source, cache and project.
Keep the configuration outside them in a regular file of at most 16 KiB.
Write UTF-8 JSON with exactly these fields. Replace the example paths with
absolute paths and the placeholder with **64 lowercase hexadecimal characters**
from a trusted Ed25519 public key. On Windows use paths such as
`C:/Lite/cache` in JSON. Use a private directory for the cache.

```json
{
  "schema_version": 1,
  "source": "/absolute/path/to/release",
  "cache": "/absolute/path/to/cache",
  "public_key": "<independently trusted public key>",
  "channel": "preview",
  "min_generation": 1
}
```

- Obtain the key, channel and positive generation floor independently of the
  registry. Never use a key found in a download as the basis for trust.
  Keep credentials and the signing seed out of this file.
- `source` names the directory containing `index.json` and `index.sig`.
  For a remote source use a direct HTTPS base URL without credentials,
  query, fragment or redirects. Plain HTTP is for loopback fixtures such
  as `http://127.0.0.1:8080/preview`. No public endpoint is assumed.
- Use one increasing generation sequence per key, channel, host and CLI
  digest. Retain the cache across updates. Changing mirrors keeps the same
  generation history. The client rejects an older index and different bytes
  at the same generation. Investigate either failure. Issue a correction
  under a higher generation, including when restoring older content.
- A new cache, new key or different CLI can lack that history. Before
  changing any of them, pin a current floor obtained through a trusted
  channel. Local state alone cannot protect a fresh installation from replay.
  Update the trusted key explicitly on rotation.

### Cache and recovery

`list`, `fetch` and `new` authenticate and cache the index before selecting
content. Inspect `data.index_sha256` and `data.generation` across calls.
If a release changed between listing and creation, recheck the selected
profile against the new index. A base selection needs the project archive
and its full SDK. A delta selection needs its own project,
the delta SDK and the base SDK. The CLI verifies cached files and coordinates
writers for the same object. Interrupted transfers use `blobs/<sha256>.part`.
Completed blobs use `.ccl` and the unpacked base lives under `bases/`.
Persistent lock files are normal.

Retry the same request after an interrupted transfer. The client ignores
proxy environment variables. Serve unencoded files with one exact
`Content-Length` and no `Transfer-Encoding`. For a partial file of N bytes
out of L, `Range: bytes=N-` requires HTTP 206,
`Content-Range: bytes N-(L-1)/L` and a length of L minus N. A server that
ignores the range leaves the transfer incomplete.

Check `data.blobs` by role (`project`, `sdk`, optional `base`),
`data.cache_hit` and `data.transferred_bytes` on `fetch` or `new`.
The count excludes index and signature traffic. A complete hit requires
the template and every required SDK archive.
Allow disk space for compressed files, an unpacked base, temporary
verification and each project's installed SDK. The optional
[macOS store](watcher-lite.md#storage-and-incremental-builds) shares
verified file content between projects independently of this transfer cache.

| Situation | Action |
| --- | --- |
| Preparing for disconnection | Run `fetch` for every intended case, then repeat with `--offline` while the configuration still points at the same source. Offline mode on `list`, `fetch` and `new` reads only the cache, even for a directory source. |
| Cache miss | Reconnect to the approved source and repeat the fetch without `--offline`. A cached index alone cannot create a new project. |
| Signature, generation or digest failure | Preserve the error, index digest and trust settings. Check the source with the operator. Restore known-good state or provision a fresh private cache with a current trusted floor. Never lower the floor to make a retry pass. |
| Missing case, incompatible CLI or changed fixed inputs | Obtain a matching release or select Full explicitly. Keep existing project files and original import history. Lite does not silently switch backends. |

## Produce a kit

Use the [Lite packaging Skill](../../skills/codecraft-development-lite-package/SKILL.md)
for contributor steps. Start from a reviewed checkout with the
[declared producer tools](watcher-lite.md#prepare-a-reference) activated.
Use the same release CLI throughout. Check the actual SDK revision,
compiler, source inputs and redistribution rights for each host.

```sh
codecraft lite candidates
codecraft lite candidates --target esp-idf/sensecap-watcher
codecraft lite candidates --target esp-idf/reterminal-sticky --interface display
codecraft context --target esp-idf/sensecap-watcher --example touch_read --task build
```

`candidates` queries local Target declarations and platform eligibility.
Inspect qualified IDs in `data.profiles` and reasons in `data.rejected`.
Even with a Target filter, IDs include the board and any required variant.
Repeat `--interface` to require all named interfaces in one example.
Do not infer that two different profiles can be linked together.
The [comparison matrix](watcher-lite.md#profile-scope) currently spans eight
boards, 30 examples and 33 cases including both Indicator variants. Only
`registry list` describes the available profiles in a signed release.

For a [new board](ai-guide.md#adding-a-new-board), the
[ESP-IDF adapter](../../platforms/esp-idf/lite/mod.rs) checks the declared
ESP32-S3 and ESP-IDF 6.0.2 toolchain, example name, BIN format and selected
inputs. Include the example and main CMake files, `main/main.c`,
`sdkconfig.defaults` and any selected variant profile in the source graph.
Check `context` for every example and variant. A candidate still needs
native capture, full versus Lite comparisons and signed installation tests
on each intended host. Resolve rejections before expanding a release.

For a fresh single-board run, unset other `CODECRAFT_LITE_*` selections.
The following macOS example creates a private workspace outside Git.
Use the release executable built by the test for the remaining commands,
for example by putting the checkout's `target/release` first on PATH
when using the default Cargo target directory.

```sh
umask 077
WORK=$(mktemp -d "$HOME/lite.XXXXXXXX")
KIT="$WORK/kit"
CODECRAFT_LITE_TARGET=esp-idf/sensecap-watcher \
CODECRAFT_LITE_KIT_OUTPUT="$KIT" \
cargo test --locked --release --package codecraft --test lite_matrix -- --ignored --nocapture
```

Use `CODECRAFT_LITE_TARGET=all` in a separate run for the full set.
For a single board, include every example and variant. The kit uses
qualified IDs and selects `sensecap-watcher--touch_read` when available,
otherwise the first profile in lexical order. A one-profile kit has only
a full archive. [Resume instructions](watcher-lite.md#retain-or-resume-a-matrix)
explain how to reuse trusted comparison inputs and identify earlier builds.

Set `KIT_SHA256` to the successful producer's `kit_sha256` for **kit.json**.
Keep the kit pristine. Run `kit start` only on a separate working copy.

```sh
codecraft lite kit check --kit "$KIT" --sha256 "$KIT_SHA256"
codecraft lite kit zip --kit "$KIT" --sha256 "$KIT_SHA256" --output "$WORK/kit.zip"
```

`check` verifies the CLI, locks, exact project contents and reconstructed
packages without running them. Use fresh native-only templates with no
selected toolchain or cloud Skills. Additional files outside the imported
graph and generated application files are rejected even after a relock.
Keep links, extra directories and setup state out of the kit.

For explicit size budgets, add `--max-archive-bytes N`
for each SDK archive and `--max-delta-bytes N` for each delta. Set
`CODECRAFT_LITE_MAX_ARCHIVE_BYTES` and `CODECRAFT_LITE_MAX_DELTA_BYTES`
to apply the corresponding limits in a kit-producing matrix run. Unset
both when running comparisons without kit creation.
Check `target_count`, `example_count` and `profile_count` separately.
The last includes each variant. `archive_bytes`, `installed_bytes` and
logical `reuse_bytes` measure different quantities. None measures the
entire first installation.

The ZIP contains the kit at its root, including the CLI. Record its
`data.sha256`, file count and size. Use `lite kit start`
after [verifying the extracted ZIP](watcher-lite.md#verify-a-local-zip).
Keep the ZIP digest separate from the catalog pin. A ZIP transfer and the
signed registry below are independent delivery methods.

### Select a board or profile

A producer can prepare smaller self-contained ZIPs locally without
recompiling the SDK. Start with a verified, pristine kit containing the
desired Target. For example, on a multi-board kit that includes Sticky,
choose a new output path outside the source kit.

```sh
STICKY="$WORK/sticky-display"
codecraft lite kit select --kit "$KIT" --sha256 "$KIT_SHA256" \
  --target esp-idf/reterminal-sticky --example epd_hello --output "$STICKY"
```

Omit `--example` to include every available example and variant for the
chosen Target. For one variant-specific example, provide both `--example`
and the exact `--variant`. Selection preserves profile IDs. When the
original base is absent the first selected ID in lexical order becomes
the base. The resulting kit contains everything required for its own
deltas. Sending a single original delta would leave out that dependency.

Check `data.source_kit_sha256`, `data.profile_count`, `data.base` and
`data.archive_bytes` (SDK archives only). Set `STICKY_PIN` to the new
`data.kit_sha256`. Record the ZIP digest separately.

```sh
codecraft lite kit check --kit "$STICKY" --sha256 "$STICKY_PIN"
codecraft lite kit zip --kit "$STICKY" --sha256 "$STICKY_PIN" --output "$WORK/sticky-display.zip"
```

Verify a freshly extracted copy. Use the
[offline setup procedure](application-workflow.md#install-from-a-kit-without-compiling)
with its own pin and bundled CLI. Repacking can change an archive digest.
Keep the original kit for projects already bound to that archive.

## Stage and sign locally

Start with the pristine kit and its pin. Choose a new output directory
outside the kit under an existing parent. This example uses a fresh local
`preview` channel. For an existing stream, choose a generation above the
last issued value and use it consistently.

```sh
RELEASE="$WORK/release"
codecraft lite registry stage --kit "$KIT" --kit-sha256 "$KIT_SHA256" \
  --channel preview --generation 1 --output "$RELEASE"
```

Review the resulting **unsigned** directory and set `INDEX_SHA256` to the
reviewed `data.index_sha256`. The [registry schema](../../tools/cli/src/lite_registry/schema.rs)
uses a version 1 index of at most 256 KiB containing a channel, generation,
Kit v2 catalog and one project digest and size per profile. The channel
starts with an ASCII letter or digit and allows letters, digits, dots,
underscores and hyphens up to 64 characters. By default the client derives
object paths as `blobs/<sha256>.ccl`. The registry carries no CLI download.

For individual release assets, add `--flat` to the staging command before
review and signing. The signed index then includes `flat: true` and each
`<sha256>.ccl` sits beside `index.json` and its detached signature.
The trust configuration stays the same. Staging writes local files only.
For both layouts inspect `data.downloads[profile]` on `stage` or `list`.
Each entry lists paths for `project`, `sdk` and `base` (null if unused).
`bytes` totals the required cold archives for that profile, excluding
registry metadata and the CLI.

For a flat local source, keep the signed index and signature together with
all listed archives for each desired profile. Use a directory source to
populate the verified cache before passing `--offline`. Remote use requires
a direct HTTPS mirror that satisfies the transfer rules above. A GitHub
Release URL which redirects cannot serve as a live registry endpoint.
Use a verified ZIP or an imported local directory in that case.

For a disposable local trial only, create a fresh private seed in the
workspace with `openssl rand -out "$WORK/trial.seed" 32` under the private
umask above and set `SEED_FILE="$WORK/trial.seed"`. For a real release use
an authorized signing environment with its own protected key. The signer
requires a raw 32-byte Ed25519 seed outside Git, with no links and mode
0400 or 0600 on Unix. Keep it separate from every distributable artifact.

```sh
codecraft lite registry sign --index "$RELEASE/index.json" \
  --index-sha256 "$INDEX_SHA256" --key "$SEED_FILE" --output "$RELEASE/index.sig"
```

For this private trial set `PUBLIC_KEY_HEX` to `data.public_key` returned by
your own signer. For a release compare it with the independently pinned key.
Check that the signing result matches the approved digest and generation.

```sh
codecraft lite registry verify --index "$RELEASE/index.json" \
  --signature "$RELEASE/index.sig" --public-key "$PUBLIC_KEY_HEX" \
  --channel preview --min-generation 1
```

The detached 64-byte Ed25519 signature covers `codecraft-lite-registry-v1`
followed by one zero byte and the exact JSON bytes. Reformatting invalidates
it. `verify` checks the index against the supplied policy. Use `fetch` and
`new` to check the referenced content. The [single-archive index](watcher-lite.md#authenticate-an-archive)
uses a different signature domain and structure. Neither signs a firmware
image. Older kits require [explicit migration](watcher-lite.md#switch-backends-and-recover).

For the local trial set `TRUST="$WORK/trust.json"`, `APP="$WORK/watcher-touch"`
and create a private cache directory with `mkdir "$WORK/cache"`. Save the
[configuration](#configure-trust) at `$TRUST` using the actual absolute paths
for `$RELEASE` and `$WORK/cache` and the trial public key. JSON does not
expand shell variables. Now [create and build the project](#create-an-application).

## Acceptance criteria

Record results separately for each host, CLI digest, SDK, Target, example
and variant. These criteria define what to check. A local pass gives no
evidence of publication, remote availability or physical behavior.

| Stage | Required checks |
| --- | --- |
| M12 Index and capability selection | Compare the signed profile set with the intended cases. Reject unknown schema, duplicate fields, altered bytes, wrong key, channel, host, CLI, variant, rollback and conflicting generations. |
| M13 Downloads and shared cache | Exercise cold fetch, interruption and range resume, concurrent access, a delta before its base, reuse and offline creation. Reject corrupt or incomplete content and preserve existing destinations. |
| M14 Development Skills | Follow the [portable workflow](application-workflow.md#esp-idf-lite) with a configured registry, an offline cache and an unconfigured Full project. Verify explicit selection, source-only relocking and failure recovery. |
| M15 Contributor packaging | Produce single-board and mixed kits, including both Wio Tracker examples and both Indicator variants. Check every lock and digest, extract the actual ZIP and compare first and repeated builds. |
| M16 Release process | Repeat qualification independently on native macOS arm64 and Windows x64. Review exact artifacts and signing identity before any separately authorized publication. |
| M17 Compatibility and performance | Compare candidates with the current Target set. For each addition, exercise eligibility, mismatches, native comparison, signed creation and performance budgets. Keep new or rejected cases visible until qualified. |
| M18 Factory delivery | Compare the complete Lite bundle against the native merger on identical inputs. Check stale build rejection and offline verification without installed ESP-IDF. |
| M19 Selective delivery | Extract a standalone ZIP whose source profile required an external base. Compare exact input digests and first build. Check flat and nested staging with the intended trust policy. |
| M20 Storage | Install twice into independent projects. Check logical clone counts, independent writes, changed cached bytes, fallback behavior and separate disk measurements. |
| M21 Application files | Build additional C sources and headers, and C++ helpers on an opted-in profile. Reject unsupported components and profile drift. |
| M22 Incremental builds | Separate full image hits from object reuse. Change a header and one translation unit independently, corrupt a cached object and check recovery. |
| M23 Agent setup | Verify automatic setup from an exact project lock and trusted kit. Check mismatches, source-only checkout recovery and requested factory output. |

### Check the release locally

For changes to registry behavior, start with the [host tests](testing.md)
and follow the [repository validation scope](../../AGENTS.md#required-validation-and-delivery).
The following host checks are independent of native compilation.

```sh
cargo test --locked --package codecraft --test lite --test lite_matrix
codecraft validate --static
```

For release qualification, run the [registry comparison](../../tests/tools/cli/lite_registry_matrix.rs)
on the trusted, pristine output of the producer matrix. Use the same release
executable. This opt-in test builds applications. It stages and signs with
a test key, fetches every selection from a local source and removes that
temporary source. It then checks offline creation, original BINs, a controlled
edit and cache reuse. Keep the temporary directory outside Git and the kit.

```sh
CODECRAFT_LITE_RELEASE_KIT="$KIT" CODECRAFT_LITE_RELEASE_SHA256="$KIT_SHA256" \
cargo test --locked --release --package codecraft --test lite_registry_matrix -- --ignored --nocapture
```

The test defaults to `preview`, generation 1. Set
`CODECRAFT_LITE_RELEASE_CHANNEL` and `CODECRAFT_LITE_RELEASE_GENERATION`
for another candidate. Check `LITE_REGISTRY_SAMPLE` for each intended case,
the index digest in `LITE_REGISTRY_SUMMARY` and the final
`LITE_REGISTRY_MATRIX passed profiles=33` for the current all-board run.
Expect the selected profile count for a single board.

Set positive integer limits in milliseconds before the run, or leave unused
variables unset. The limits apply to each profile individually.

| Variable | Timed operation |
| --- | --- |
| `CODECRAFT_LITE_MAX_NEW_MS` | Offline project creation from a populated cache |
| `CODECRAFT_LITE_MAX_BUILD_MS` | Initial Lite build |
| `CODECRAFT_LITE_MAX_EDIT_MS` | Reviewed edit relock and build |
| `CODECRAFT_LITE_MAX_UNCHANGED_MS` | Repeated unchanged build |

Compare like-for-like hosts and profiles. The summary's P50 and P95 span
different profiles, with one sample each and shared caches. Measure cold
network transfers, system-level isolation and
[Watcher P95 benchmarks](watcher-lite.md#performance-measurements)
separately. Record failed, skipped and unrun checks alongside successes.

### Test a macOS package

Select `phase=macos-test` in the manual [Lite workflow](../../.github/workflows/lite-release.yml).
The default runs only on macOS arm64. It compares all 33 eligible ESP32-S3
profiles, tests offline creation and verifies two independently written ZIPs.
Leave `macos_limits` empty to record measurements without performance limits,
or supply the six limits described below. Size and timing limits remain
mandatory for both hosts in the release candidate phase.

The `lite-test-aarch64-macos` workflow artifact contains the CLI, `kit.zip`,
`kit.json`, the unsigned registry, checksums and provenance. Use the
[offline kit procedure](watcher-lite.md#start-from-an-offline-kit) after
reviewing its checksums. A test artifact cannot supply either release
candidate to the signed draft phase.

### Qualify the standalone x64 preview ZIPs

[Native Lite preview ZIPs](../../.github/workflows/lite-preview.yml) is a
read-only producer. Its push trigger is limited to changes to the preview
workflows or their SDK action on `codex/lite-integration`. Each native job
uses a fresh GitHub-hosted runner. Linux runs on Ubuntu 22.04 and Windows
runs on Server 2022. The host is the development computer. The SDK target
remains ESP32-S3. These jobs do not use release credentials, sign an index
for distribution or publish a release.

For a push that matches these paths, use `[windows-only]` or `[linux-only]`
in the head commit message to limit the host. With `[probe]` the workflow
runs a diagnostic Sticky display comparison on each selected host without
producing a distributable ZIP. Omit it for the complete comparison. A manual
run can select the host once the workflow exists on the default branch.

For each selected host, the [native workflow](../../.github/workflows/lite-native.yml)
builds the CLI and verification executables together. The same CLI bytes
must be used for all captures and the final assembly. The eight parallel
groups distribute all 33 candidate profiles. Every profile must match its
Full reference, pass an observable edit and reuse unchanged results. The
assembly job requires the exact profile set and verifies the saved inputs
against fresh exports and the pinned toolchain. It tests the combined kit,
selects the standalone Sticky display kit, writes each ZIP twice, compares
the digests and runs the offline registry comparison with a test key.
Finally it extracts both ZIPs, verifies their catalogs and CLIs, and builds
and verifies a Sticky factory image without activating ESP-IDF.

Review only the `lite-preview-Linux` and `lite-preview-Windows` results of
successful host jobs. The producer binaries and intermediate checkpoints
are temporary CI inputs. Do not attach them to a release. Before publishing
an authorized preview, verify the final artifact against the job receipts,
include corresponding source information and notices, and pin each ZIP,
catalog and CLI in the [agent setup guide](agent-client-setup.md#prepare-the-lite-preview).
Use a versioned pre-release tag on the integration branch. Re-download and
compare the published bytes. Existing applications keep their original CLI
and locks. If a release must be corrected, use a new tag and new pins.

### Review a release candidate

The manual [Lite release workflow](../../.github/workflows/lite-release.yml)
is separate from the [stable CLI release](rust-cli.md#maintainer-release-procedure).
Dispatch and upload require authorization. The workflow targets native
macOS arm64 and Windows x64. It currently requires eight Targets,
30 examples and 33 profiles. When qualifying a new Target, review the
expected set in the workflow and coverage tests together. Check both
host results before signing.

1. Select `phase=candidate`, the intended channel and a new generation
   between 1 and 9007199254740991 without leading zeros. Leave draft inputs empty.
   Supply `macos_limits` and `windows_limits` as separate JSON objects
   with positive integer values for `archive_bytes`, `delta_bytes`,
   `new_ms`, `build_ms`, `edit_ms` and `unchanged_ms`. Choose thresholds
   from comparable measurements on each host.
2. Review `lite-candidate-aarch64-macos` and `lite-candidate-x86_64-windows`.
   For each, inspect `provenance.json`, `SHA256SUMS`, CLI, `kit.json`,
   `kit.zip` and staged `registry/`. Establish the CLI digest independently
   before restoring execute permission on macOS or running it. Check the
   extracted kit. Sign each existing index on its matching host with the
   [local signing command](#stage-and-sign-locally), passing its reviewed digest.
   Keep private keys outside CI. The test signature grants no release trust.
3. For a separately authorized `signed-draft` run, keep the upstream main
   revision, channel and generation unchanged. Leave both limits fields
   empty. Supply the successful `candidate_run` ID. Each of `macos_review`
   and `windows_review` contains
   the lowercase SHA-256 of that host's `SHA256SUMS`, a literal colon and
   the detached signature as 128 lowercase hex characters. Configure the
   protected `lite-release` environment with main-only access, required
   reviewers and the trusted `CODECRAFT_LITE_PUBLIC_KEY` public variable.

Both candidate and draft artifacts have seven-day retention. In the
`lite-signed-draft` artifact, `DRAFT-SHA256SUMS` covers each host's original
`SHA256SUMS` and separate `registry/index.sig`. This artifact is a workflow
download. A release still requires review and explicit publication authority.
Workflow artifacts and release download pages are unsuitable registry
base URLs. For a separately approved deployment, expose each verified host
directory through a compatible static origin, make every blob available
before switching the index and signature together, and test each intended
case from a fresh consumer. Keep the CLI and trust bootstrap independent.
