---
name: codecraft-development-develop
description: Create and modify applications for supported Seeed devices, including signed ESP-IDF Lite templates. Use when choosing a board, starting a firmware project, adding device features, continuing an application or routing reference-repository contributions.
---

# Develop

Start from the user's repository or application workspace, outside this Skill's
installation directory. For a signed Lite template without a checkout, follow
the creation steps below first. Read the workspace's AGENTS.md and
`docs/development/application-workflow.md`. Links below refer to the matching
paths in that workspace when this Skill is installed elsewhere. If a required
workspace is unavailable, ask for its location and continue independent planning.

Use the [workspace entry and routing](../../docs/development/application-workflow.md#workspace-entry-and-routing).
Preserve an existing project's Target, example, variant, custom rules and user
changes. Do not restart device selection or create another project merely because
the user changes agent clients.

| Situation | Next action |
| --- | --- |
| Existing application | Read project.yaml and the current changes; obtain only the relevant Target/task context and implement the requested feature in that application |
| New application, device chosen | Preserve the selected software stack and sourced hardware revision; obtain context and select an existing example matching the requested functions |
| New application, device undecided | Use discover and, when needed, ideate; compare actual candidates and ask only for missing constraints that change the choice |
| Environment missing or mismatched | Use setup guidance for the locked backend. Only Full needs the active native SDK |
| Build requested or needed for changed native inputs | Use build guidance for this workspace; an application uses build-project rather than reference Target validation |
| Failure | Use debug guidance and the actual error; do not repeat an unchanged failed operation |
| Device write requested | Use device-test guidance with the identified board/port and existing valid session authorization |
| Reference repository contribution | Apply the root contribution routing table and affected owner rules; do not impose package-maintenance procedures on ordinary applications |

Commands use `codecraft <command>` from the selected root, or an explicit
`--root` for context/discovery. Run `context --target <id> --task <task>` with
`--example` and `--variant` when applicable. Read the returned Device, Target,
Platform and task sources that affect the requested behavior, rather than loading
all boards or every workflow. A context result is not hardware verification.

## Choose the backend before creation

For a new ESP-IDF application, follow the reference AGENTS.md first-run
instructions before installing tools. Honor an explicit Full choice.
Prefer [Lite](../../docs/development/application-workflow.md#esp-idf-lite)
when the host, requested functionality and output match a trusted profile.
Keep an existing application's locked backend. For new projects, distinguish
an application BIN from a complete factory image before installing tools.
Mac Preview 1 supports single-file application BINs. Later previews and current
kits can support factory images and multiple C files. Check the verified
CLI's help and the selected profile. Use Full for custom briefs, explicit
Skill selections, new dependencies, BSP or configuration changes.

For a plan-first request, present the plan before implementation or a build.
For the reference checkout's pinned preview, use the
[offline kit workflow](../../docs/development/application-workflow.md#use-a-verified-offline-kit)
with setup. It needs no preinstalled CLI or registry configuration. For
a verified Preview 2, Preview 3 or current local kit, use the setup Skill to
bind the exact project without compiling. Use the build Skill when a factory image is requested.

For a signed registry template, follow these steps.

1. Check the trusted CLI's `codecraft lite registry --help` and `codecraft new --help`.
   Use the supplied trust file or the path in `CODECRAFT_LITE_CONFIG`.
   Without it, skip registry access. If Lite was requested, explain the missing
   configuration and offer Full or a separately verified local kit.
2. For signed templates, use `codecraft lite registry list --config <file>`
   with the trusted installed CLI. Match the exact Target, example and variant
   in `data.profiles`. The host and CLI digest must match the signed index.
   Never substitute an unsigned source, another profile or a registry-supplied CLI.
3. Run `codecraft new --backend lite --lite-config <file> --target <id> --example <name> --output <new-path>`.
   Add `--variant <id>` for a variant profile only. Use `--offline` on both
   commands for cache-only work. If a profile is missing or verification fails,
   explain why and offer Full. Never switch silently.
4. Check `data.backend`, `data.profile` and `data.path` on success. Read the
   export's rules, run discover and context from that project, then use
   `codecraft verify-project .`. Lite is already installed and locked.
   Use `codecraft lock-project .` after reviewing supported source edits.

With the current Lite CLI, keep `main/main.c` and place additional C files
and local headers directly beside it. Compiling `.cpp` requires a profile
captured with C++ support. Keep CMake, the component graph, SDK configuration
and partitions fixed. Before an explicit move to Full, register any added
translation units in the application's CMake source list.

For Full (the default), use `new --target <id> --example <name> --output <new-path>`;
prefer ignored projects/<name> inside the reference checkout and support explicit
external paths. Add `--brief <file.json>` for a confirmed brief and `--variant`
when required. Keep project intent in project.yaml and generated rules in their
marked region; preserve custom rules outside it.

`codecraft new` exports only the BSP files needed by the chosen single example.
When combining additional peripherals on the same board (for example audio +
knob), copy the required `.c`/`.h` files from that board's `bsp/` directory,
update `bsp.cmake` to register them, and run `codecraft lock-project .` before
building.

After reviewing intended application/environment changes, explicitly update the
project lock as appropriate and use `build-project <application-path>` for a build.
Preserve immutable import provenance. Reuse current task authorization rather
than asking again for each ordinary edit. A build does not authorize flashing,
full-chip erase, a cloud call or publication.

For inference features, read only the selected independent capability Skill and
contract.json; use explicit `--skills` selections. For SenseCraft platform or Hub
operations, follow the [external platform route](../../docs/development/application-workflow.md#external-platform-operations).
Keep application logic separate from native BSPs and preserve the selected
[composition](../../docs/development/application-workflow.md#native-composition)
and [hardware variant](../../docs/development/application-workflow.md#hardware-variants-and-evidence).
Finish with changed files, actual check/build results and any remaining task limits.
