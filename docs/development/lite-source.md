# Local Lite builds from ESP-IDF source

This experimental path targets reTerminal Sticky on macOS arm64. The consumer
uses a matching development CLI and a signed **local directory** of SDK packs.
No online release is available for this path. The
[Preview 2 template workflow](agent-client-setup.md#prepare-the-mac-preview)
and the [template registry](lite-distribution.md) remain separate.

## Consumer inputs

- Use a private copy of a Sticky export containing one project under
  `devices/reterminal-sticky/targets/examples/`, its sibling Target BSP and
  `platforms/esp-idf/cmake/bsp.cmake`. Alternatively, select the native CMake
  project directory directly. A standalone root with its own `bsp/` and the
  reviewed helper under `platforms/` needs `--target esp-idf/reterminal-sticky`
  on both commands below.
- Keep the declarative CMake 3.22 project with `MINIMAL_BUILD ON`, explicit
  `EXTRA_COMPONENT_DIRS`, the BSP composition in `bsp.cmake` and the reviewed
  BSP registration. List C units in `main/CMakeLists.txt` with
  `idf_component_register`, `INCLUDE_DIRS "."` and explicit `REQUIRES`
  including `bsp`. Use literal, contained header paths. Keep all local headers
  and C assets such as font arrays. Dynamic CMake logic, arbitrary generators
  and C++ are outside this source workflow.
- Keep `sdkconfig.defaults` with `CONFIG_IDF_TARGET="esp32s3"`, the native
  manifests and `partitions.csv`. Declare managed versions as literal registry
  constraints in `main/idf_component.yml`. Keep `dependencies: {}` in
  `bsp/idf_component.yml`. The source workflow uses the defaults file alone.
  The custom CSV uses explicit offsets and sizes for `nvs`, `phy_init` and
  one `factory` application in that order, without flags. Only unsigned,
  unencrypted factory images are in scope.
- Preserve an existing native `dependencies.lock`. Its graph and hashes must
  match a signed solution. Without this lock the resolver selects compatible
  versions from the available solutions. The source inputs need no previous
  CodeCraft lock, generated `sdkconfig`, `managed_components/` or `build/`.
  Never remove a lock to bypass a mismatch.

## Plan and build

Set `APP` to the export, `REGISTRY` to the local source registry and `STORE`
to a separate private cache. Obtain `PUBLIC_KEY` independently from the trusted
producer as a hex Ed25519 public key. Verify the CLI digest and host against
the producer's records before running it. Check that `codecraft lite plan --help`
and `codecraft build-project --help` expose this workflow.

```sh
codecraft lite plan "$APP" --registry "$REGISTRY" --public-key "$PUBLIC_KEY" --store "$STORE"
codecraft build-project "$APP" --from-source --backend lite --firmware factory \
  --registry "$REGISTRY" --public-key "$PUBLIC_KEY" --store "$STORE"
```

Review the chosen solution and required bytes before building. The selected
configuration, ordered component requirements and managed versions must be covered
together. If no solution matches, report the failed constraint and request
coverage for that public configuration. Never mix libraries by filename or
silently install Full.

After a successful build, repeat the build command with `--offline --frozen`
to check replay with the existing store and lock. An offline cache miss
requires the missing trusted content. Preserve trust history on signature,
expiry or generation errors. Confirm successful verification and check
`app.bin`, `firmware.bin`, `flash-manifest.json` and `SHA256SUMS` in the
reported output directory. A merged write may overwrite persistent data,
including NVS. Building does not authorize a device write or establish
physical compatibility.

## Produce a local registry

Use a trusted checkout and the corresponding development CLI. Activate
ESP-IDF 6.0.2 at clean revision `7101770dc6db2667b3c477cc31365dd1acd6db4e`
with the Xtensa `esp-15.2.0_20251204` toolchain. Prepare a clean, successful
Full build under `build/` for each public neutral project. Use `PROJECT_VER=1`,
`TZ=UTC` and `SOURCE_DATE_EPOCH=1735689600`. Supply
`CONFIG_APP_REPRODUCIBLE_BUILD=y` as an additional producer defaults file
while keeping the project defaults aligned with the consumer declarations.
Keep private source trees and historical application binaries out of the
producer. Set `NEUTRAL` to a neutral native project root and `COMPILER` to
the `xtensa-esp-elf` installation root containing `bin/`.

Use a new `REGISTRY` directory and an authorized local test key. Set `SEED`
to the path of a private file containing a 32-byte Ed25519 seed encoded as
64 hex digits, with permissions 0400 or 0600, outside Git and the registry.

```sh
codecraft lite source-produce --project "$NEUTRAL" --compiler "$COMPILER" \
  --target esp-idf/reterminal-sticky --registry "$REGISTRY" --key "$SEED" --generation 1
```

Repeat `--project` in the same invocation for additional supported
combinations. Increase the generation when replacing a catalog. Record
the public key, host, CLI digest, registry generation and input revisions.
Test with an empty consumer store and compare the resulting application
and factory images with an independent Full build using the same source,
epoch and configuration. Record cache reuse and fresh compilation separately.
This procedure stays local and grants no permission to publish.

## Local parity regression

For an independent end-to-end check, prepare a trusted **source-only** export
including its original native lock. Set the two Full paths to fresh application
and merged images built separately with the same pinned dependencies and epoch.
The test runs the current release CLI in fresh workspaces with a minimal
environment. It checks both the locked and unlocked import, frozen offline
replay, compile counts and both image hashes. Keep the fixture and all
outputs outside Git. Use an OS sandbox when testing file and network isolation.

```sh
export CODECRAFT_SOURCE_FIXTURE="$APP"
export CODECRAFT_SOURCE_REGISTRY="$REGISTRY"
export CODECRAFT_SOURCE_PUBLIC_KEY="$PUBLIC_KEY"
export CODECRAFT_SOURCE_FULL_APP="$FULL_APP"
export CODECRAFT_SOURCE_FULL_FACTORY="$FULL_FACTORY"
cargo test --locked --release -p codecraft --test lite_source \
  clean_source_matches_full_with_and_without_native_lock -- --ignored
```

A direct HTTPS mirror can serve the same signed files without redirects.
The source client retrieves the index and signature, then requests only the
missing SHA-256-named Zstd streams. Plain HTTP is restricted to local test
fixtures. Use `--max-download-bytes` to limit SDK pack payloads before transfer.
Bootstrap, metadata, transport overhead and retries are separate costs.
