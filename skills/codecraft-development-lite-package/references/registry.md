# Review a local Lite registry release

## Rehearse with a test key

For a requested end-to-end acceptance run from a checkout, use the
[checked pristine kit](producer.md#verify-the-kit-and-zip) produced by
the same release CLI. Set `KIT` to its absolute path and `PIN` to the
trusted digest of `kit.json`. Keep the temporary directory outside Git.

```sh
CODECRAFT_LITE_RELEASE_KIT="$KIT" CODECRAFT_LITE_RELEASE_SHA256="$PIN" \
cargo test --locked --release --package codecraft --test lite_registry_matrix -- --ignored --nocapture
```

The test stages a disposable registry, uses a synthetic signer, fetches
all profiles, removes its temporary source and tests offline creation,
builds, edits and unchanged rebuilds. It executes the packaged tools.
Check the final profile count and each sample. For approved per-case
timing limits, set `CODECRAFT_LITE_MAX_NEW_MS`, `CODECRAFT_LITE_MAX_BUILD_MS`,
`CODECRAFT_LITE_MAX_EDIT_MS` and `CODECRAFT_LITE_MAX_UNCHANGED_MS` in
positive milliseconds as applicable. One sample per case cannot establish
repeat-run latency percentiles for that case. A rehearsal leaves the
distribution candidate unsigned.

## Stage an unsigned candidate

Start with the [checked pristine kit](producer.md#verify-the-kit-and-zip).
Keep `KIT` and the trusted `kit.json` digest `PIN` from that step.
Use a new absolute `RELEASE` directory outside the kit. These POSIX shell
examples use the first generation of a fresh local `preview` channel.
For an existing stream, take the approved channel and next positive
generation from the release record. Never reuse a generation for changed
content.

```sh
codecraft lite registry stage --kit "$KIT" --kit-sha256 "$PIN" \
  --channel preview --generation 1 --output "$RELEASE"
```

Record `data.index_sha256`, profile count, host and CLI digest from the
stage result and catalog. Review the exact `index.json`, its embedded Kit
v2 and one project per profile. Check the expected templates and SDKs
under `blobs/<sha256>.ccl` against their lengths and digests. Check source
provenance, notices, redistribution rights and absence of private inputs.
Keep this unsigned directory for review if staging is the requested scope.

## Sign and verify

Use the registry commands for this multi-profile index. Standalone
`lite sign` uses a different signature domain. Keep tests on disposable
test keys isolated from production. If authorization or a signing key is
missing, leave signing pending and report the unsigned digest.

For authorized signing, set `INDEX_PIN` to the reviewed digest. Pass
`SEED_FILE` as a path to an existing raw 32-byte Ed25519 seed outside Git,
inputs, outputs and caches. Restrict access to the signer. Unix requires
mode 0400 or 0600 and a single link. Keep seed bytes out of logs, command
arguments, configuration and artifacts.

```sh
codecraft lite registry sign --index "$RELEASE/index.json" \
  --index-sha256 "$INDEX_PIN" --key "$SEED_FILE" --output "$RELEASE/index.sig"
```

Verify with the independently trusted 64-character lowercase hex
`PUBLIC_KEY`, channel and generation floor. Use the exact index bytes,
including whitespace, and the raw detached signature. Confirm the verified
index digest and generation match the intended release.

```sh
codecraft lite registry verify --index "$RELEASE/index.json" \
  --signature "$RELEASE/index.sig" --public-key "$PUBLIC_KEY" \
  --channel preview --min-generation 1
```

## Exercise a local consumer

Set `TRUST` to a separate JSON file for the test. Replace the example
absolute paths and public key with trusted values. Keep the empty private
cache outside the release and application. On Windows use absolute drive
paths with forward slashes or escaped backslashes.

```json
{
  "schema_version": 1,
  "source": "/private/work/release",
  "cache": "/private/work/cache",
  "public_key": "<independently pinned public key>",
  "channel": "preview",
  "min_generation": 1
}
```

Run the same trusted CLI on the package's host. Populate the cache from
the local directory first. `--offline` reads only cached signed metadata
and blobs. Match the exact profile tuple in `data.profiles`. For a Target
with variants, add the same `--variant` to fetch and creation.

```sh
codecraft lite registry list --config "$TRUST"
codecraft lite registry fetch --config "$TRUST" \
  --target esp-idf/sensecap-watcher --example touch_read
codecraft lite registry list --config "$TRUST" --offline
codecraft lite registry fetch --config "$TRUST" --offline \
  --target esp-idf/sensecap-watcher --example touch_read
```

Compare the index digest, channel and generation on every result. Require
the repeated fetch to report a cache hit and zero blob transfer bytes.
Account for project and SDK blobs plus a base when the profile is a delta.
Metadata and the separately trusted CLI contribute to total transfer costs.

For a requested installation test, set `APP` to a new private path. Use
the signed template unchanged. Omit `--brief` and `--skills`.

```sh
codecraft new --backend lite --lite-config "$TRUST" --offline \
  --target esp-idf/sensecap-watcher --example touch_read --output "$APP"
codecraft verify-project "$APP"
```

Creation installs and binds the SDK. Review the exported application rules
and confirm trust in the bundled compiler. For build acceptance, run
`codecraft build-project "$APP"` twice with the producer SDK absent.
Require the Lite backend, matching tuple and successful current receipt.
Compare both BIN digests with the signed profile's `bin_sha256` and check
the second cache hit. Repeat with distinct paths for all requested cases.
Report which cases and hosts remain untested.

On integrity, signature or rollback failure, retain the evidence and
trusted generation history. Stop use of the affected candidate. Recheck
the source, signing policy and exact CLI before retrying. Never fix a
failed verification by clearing anti-rollback state. Signing authenticates
the distribution index only. Publication needs its own authorization.

## Hand off a release

For a repository release, review `docs/development/lite-distribution.md`
and the manual `.github/workflows/lite-release.yml` at the selected
revision. Keep the source commit, candidate run, channel and generation
together. Record each host's reviewed checksums, index pin, detached
signature, profile results and explicit size and timing budgets. Check
all required results on each native host before a signed draft. Keep
private signing keys offline and outside CI. Report draft creation,
publication and remote availability separately.
