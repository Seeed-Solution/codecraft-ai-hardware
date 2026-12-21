# Produce and review a Lite kit

## Select the complete board

Start in the reference checkout with `git status --short --branch`. Read
AGENTS.md, the selected Device entry and Target manifest, ESP-IDF rules
and the matching vendor entry. Follow `docs/development/watcher-lite.md`
for capture constraints and `docs/development/lite-distribution.md` for
release policy. Limit native production to a requested build or package.
For an existing artifact, go directly to [kit verification](#verify-the-kit-and-zip).

These examples use Watcher. Substitute the requested Target and repeat
`context` for every example and variant. Include `--variant` when declared.

```sh
codecraft discover --platform esp-idf
codecraft lite candidates --target esp-idf/sensecap-watcher
codecraft context --target esp-idf/sensecap-watcher --example touch_read --task build
codecraft doctor --target esp-idf/sensecap-watcher
```

Compare the candidate tuples with the Target's declared examples and all
their variants. Investigate each rejection or omission before claiming
coverage. A candidate describes potential support. A published profile
requires a verified registry entry, and hardware acceptance needs separate
evidence. Never infer an assembly from a default variant.

For production, activate the declared full ESP-IDF environment on the
actual host. Check SDK revision and local modifications, compiler identity,
dependency locks and the Rust toolchain. Use `codecraft-development-setup`
for missing prerequisites and `codecraft-development-build` for builds.
The matrix uses Cargo's release CLI. For subsequent commands, resolve
`codecraft` to that exact binary, normally under `target/release/` or the
configured Cargo target directory.

## Produce one board

Use a new absolute output directory under an existing private parent
outside the checkout. Start with no other `CODECRAFT_LITE_*` variables.
The retained single-board run needs both the explicit Target and output.
Leave example and variant filters unset to preserve full board coverage.
If the release defines archive budgets, set `CODECRAFT_LITE_MAX_ARCHIVE_BYTES`
and `CODECRAFT_LITE_MAX_DELTA_BYTES` to the corresponding byte limits.

On macOS, set `KIT` to that new path.

```sh
CODECRAFT_LITE_TARGET=esp-idf/sensecap-watcher \
CODECRAFT_LITE_KIT_OUTPUT="$KIT" \
cargo test --locked --release --package codecraft --test lite_matrix -- --ignored --nocapture
```

On Windows, use a short path in a dedicated PowerShell session. Set
`$KIT` to that new path.

```powershell
$env:CODECRAFT_LITE_TARGET = 'esp-idf/sensecap-watcher'
$env:CODECRAFT_LITE_KIT_OUTPUT = $KIT
cargo test --locked --release --package codecraft --test lite_matrix -- --ignored --nocapture
if ($LASTEXITCODE -ne 0) { throw 'Lite comparison failed' }
```

Use `CODECRAFT_LITE_TARGET=all` only for a requested all-board kit.
For a resumable run, set `CODECRAFT_LITE_KIT_INPUT` to an existing trusted
absolute directory separate from the output. Start empty or reuse trusted
qualified pairs with their private checkpoints. A retained single-board
run may use a shared all-board input directory. It selects only that
board's pairs. Preserve failed inputs and use a fresh directory if the
CLI, source or toolchain changed. Report resumed cases separately.

Require the ignored test to have actually run. Match every expected
Target, example and variant against the results. For a fresh case the
matrix builds Full, captures its SDK, compares Lite to Full byte for byte
and repeats with an observable edit to the existing `main/main.c`.
Require the edited BIN to differ from the original and both cached replays
to match. A failure, missing case or stale BIN blocks acceptance even if
files exist. Record the final profile count and `kit_sha256` from the
successful run. The retained kit stays pristine while the matrix exercises
a private copy.

## Verify the kit and ZIP

Set `KIT` to the untouched kit and `PIN` to the trusted SHA-256 of
`kit.json`. Use a trusted external CLI for the checks. The kit contains
executable tools. Keep private checkpoints, caches, logs, signing material
and unrelated files outside it.

```sh
codecraft lite kit list --kit "$KIT" --sha256 "$PIN"
codecraft lite kit check --kit "$KIT" --sha256 "$PIN"
```

Apply the release's byte budgets when specified. Set each variable to its
reviewed integer limit and omit an option if its limit is unspecified.

```sh
codecraft lite kit check --kit "$KIT" --sha256 "$PIN" \
  --max-archive-bytes "$ARCHIVE_LIMIT" --max-delta-bytes "$DELTA_LIMIT"
```

The archive cap applies to each SDK archive including the full base. The
delta cap additionally applies to each delta. Check the exact profile set,
host, base and per-profile digests. The explicit board run uses qualified
profile IDs. Its base is `sensecap-watcher--touch_read` when available,
otherwise the first ID in lexical order. Separate archive and installed bytes
from logical reuse. These figures alone cannot establish download time,
peak disk use or runtime performance.

For a requested ZIP, set `ZIP` to a new absolute file outside the kit.
Record `data.sha256` for the ZIP separately from the catalog pin.

```sh
codecraft lite kit zip --kit "$KIT" --sha256 "$PIN" --output "$ZIP"
```

Verify the outer ZIP digest before extracting into a fresh private
directory, preserving executable permissions. The kit is at its root.
Repeat `kit check` there with the original pin and limits. If build
acceptance is in scope, use `CHECK` for this writable extraction and
`PROFILE` for an actual ID from `kit list`.

```sh
codecraft lite kit start --kit "$CHECK" --sha256 "$PIN" --profile "$PROFILE"
```

Start a delta first if one exists. Check that its sibling base project
remains untouched, then start the base and remaining profiles. A one-case
kit has only the base. For each profile compare the initial BIN digest to
`bin_sha256` and repeat unchanged to confirm a cache hit. Record actual
network isolation separately from clearing SDK paths. Keep the extraction
for tests only. Stage a registry from the original pristine kit.
