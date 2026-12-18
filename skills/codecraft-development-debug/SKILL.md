---
name: codecraft-development-debug
description: Diagnose hardware build, ESP-IDF Lite registry, configuration and on-device failures.
---

# Debug

Before Lite project creation, diagnose registry errors from the command and
its output. Otherwise start from the user's repository or application workspace,
outside this Skill's installation directory. Read that workspace's AGENTS.md and
`docs/development/application-workflow.md` for workspace and task routing.
When installed elsewhere, resolve links below from the matching Skill path in
that workspace. If a required workspace is unavailable, ask for its location and
continue independent work that does not depend on it.

Begin with the existing failure output and selected project. Do not restart device
selection, reinstall a matching toolchain or run the complete repository gate
without evidence that it is relevant. Report the failing stage, first actionable
error, log path and the focused next action.

For [ESP-IDF Lite](../../docs/development/application-workflow.md#esp-idf-lite),
separate acquisition from building.

- For listing or creation failures, check the supplied trust file or
  `CODECRAFT_LITE_CONFIG`, the host, CLI digest and exact Target/example/variant.
  For an offline cache miss, explain what needs to be prefetched. Keep
  offline mode. If a transfer was interrupted, preserve partial files for a
  retry from the same source after diagnosis. A signature, channel, generation
  or digest failure blocks use of those bytes. Never lower the generation
  floor, reset trust, discard cache history or substitute another CLI to
  bypass a failure.
- For an unrecognized `--auto` or `--firmware` flag, inspect the verified
  bundled executable's help. Mac Preview 1 lacks both options. Previews 2
  and 3 include them. Verify the selected kit and executable pins together.
  Match the CLI and project to one trusted kit. Never replace the binary
  inside an existing kit or install Full as a silent fallback.
- For an existing Lite build, check `codecraft verify-project .`, the lock and
  the first compiler error. Check the permitted source paths and C++ support
  in the selected profile. Review and relock intended source edits with
  `codecraft lock-project .`. For changes to fixed inputs, explain why Full
  or a matching new profile is needed. Switch only by explicit choice.
- If factory delivery fails, check the build result, current receipt, image
  layout, digest and output path. Keep existing output directories intact.
  Report the failed stage even if an application BIN was produced. Never
  report an earlier BIN after a failed attempt.

Reproduce the smallest failing check and classify environment, configuration, code, hardware, or source conflict. Read the declared Target and device context. Change one variable at a time and rerun the failed check. Missing tools are not unsupported hardware. Do not flash experimental fixes without the current session authorization.

Commands use `codecraft <command>` from the selected repository or application root.
Use explicit paths when the terminal is in another directory.
