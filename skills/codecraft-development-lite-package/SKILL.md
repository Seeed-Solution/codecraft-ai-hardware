---
name: codecraft-development-lite-package
description: Prepare or audit ESP-IDF Lite distribution artifacts for CodeCraft contributors. Use for board kit production, ZIP checks, registry staging, signing and offline acceptance.
---

# Package ESP-IDF Lite for contributors

Work from the selected CodeCraft reference checkout or a supplied release
candidate. Resolve the links below inside this Skill. For ordinary app setup
or edits, follow the application's AGENTS.md and development workflows.

Identify the requested output, native host OS and architecture, Target,
examples, explicit variants and source revision. Separate macOS arm64,
Windows x64 and Linux x64 artifacts and results. Use a trusted `codecraft` executable
whose SHA-256 matches the producer's. A matching version string alone is
insufficient. Keep work in fresh private paths outside versioned source.

For an experimental local source registry, follow
`docs/development/lite-source.md` in the reference checkout. Capture only
public neutral Full builds with `codecraft lite source-produce`. Keep private
applications on the consumer side and the signing seed outside both the
registry and version control. The kit and template procedures below use
separate formats.

- **Produce a board kit** from the reference checkout with the
  [native comparison procedure](references/producer.md). Check the full
  Target selection and compare each original and edited application BIN.
  On the updated CLI, repeat `--interface` on `lite candidates` to require
  all named interfaces in one example. For C++ support set
  `CODECRAFT_LITE_CXX=1` during capture for all profiles in that kit.
  Test the resulting C++ compiler on a separate consumer export.
- **Audit a supplied Kit v2 or make an offline ZIP** with the
  [kit checks](references/producer.md#verify-the-kit-and-zip). Start with
  an independently trusted catalog digest. Preserve the pristine kit.
  Inspection and packaging alone require no ESP-IDF installation or build.
- **Prepare a standalone subset** with the updated CLI using
  `codecraft lite kit select --kit "$KIT" --sha256 "$PIN" --target "$TARGET" --output "$SUBSET"`.
  To narrow further, pass `--example` and the exact variant when applicable.
  Check and ZIP the new directory with its own `data.kit_sha256`. Retain
  the original kit and pin for projects bound to its archive digests.
- **Stage or authenticate a registry** with the
  [registry procedure](references/registry.md). Local staging produces an
  unsigned candidate. Only sign with authority for the specific release
  and key. Use a local source and separate private cache for acceptance.
  For flat release assets, add `--flat` when staging. Check the paths in
  `data.downloads` beside `index.json` instead of under `blobs/`. The
  signature must cover the selected layout.

For requested consumer acceptance, use a fresh verified copy with its
matching CLI. Ensure `setup --help` offers `--auto` and `build-project --help`
offers `--firmware` before using these commands. Set `APP` to the selected
pristine example and `PIN` to the trusted digest of this kit's `kit.json`.

```sh
codecraft setup --project "$APP" --auto --kit "$KIT" --sha256 "$PIN"
codecraft verify-project "$APP"
codecraft build-project "$APP" --firmware factory
```

Check the pristine application reference hash, then the separate
`data.firmware.status`, path and factory hash. Compare the merged BIN to
the native merger using identical inputs. Test source changes and cache
reuse separately. The earlier Mac preview lacks these new commands.

Check the exit code and individual results at every step. On disagreement,
preserve inputs and sanitized diagnostics, diagnose through
`codecraft-development-debug` and stop the affected release step.
Never replace a trusted pin with a value from a failing download, lower a
generation floor, weaken a budget or silently switch to Full.

Report the host, CLI digest, source and toolchain, expected and actual
cases, artifacts and digests, byte counts and failed or untested checks.
Distinguish fresh builds, resumed data, integrity checks, signature checks
and offline replay. Keep physical verification `not_run` unless separately
observed on the identified revision. Packaging grants no permission to
publish, dispatch CI, upload, flash or change Git history.
