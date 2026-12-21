---
name: codecraft-development-discover
description: Discover registered devices, Targets and native interfaces, or find matching signed ESP-IDF Lite profiles.
---

# Discover

Start from the user's repository or application workspace, outside this Skill's
installation directory. For signed Lite discovery without a checkout, use the
registry route below first. Read the selected workspace's AGENTS.md and
`docs/development/application-workflow.md` for workspace and task routing.
When installed elsewhere, resolve links below from the matching Skill path in
that workspace. If a required workspace is unavailable, ask for its location and
continue independent work that does not depend on it.

For an existing application, reuse its project.yaml selection unless the user
requests a change. For a new application, preserve a device or stack the user has
already chosen. Compare registered example inputs and native interfaces against
the requested functions; explain tradeoffs using sourced facts, not guessed
compatibility. Ask only for constraints that materially change the selection.

Use `discover --interface <id>` (repeatable) and optional `--platform <id>`. Show matching candidates, limitations and unknowns. No matches means no registered implementation, not proof about all hardware. Load `context --target <id>` before development; do not guess missing pins or board revisions.

For [ESP-IDF Lite](../../docs/development/application-workflow.md#esp-idf-lite),
check eligibility and availability separately.

- In a reference checkout, `codecraft lite candidates` with optional
  `--target <id>` reports potential build profiles from the local catalog.
  It establishes neither package availability nor hardware verification.
- For the reference checkout's pinned preview or a supplied offline kit,
  use the [verified kit catalog](../../docs/development/application-workflow.md#use-a-verified-offline-kit).
  Match the exact Target, example and variant without starting a build.
- For a requested or suitable Lite application with a user-provided trust file
  or `CODECRAFT_LITE_CONFIG`, run `codecraft lite registry list --config <file>`
  with the trusted CLI. Optionally filter by `--target <id>`. Add `--offline`
  for cache-only use. Use the returned `data.profiles` map for exact signed
  matches on this host and CLI. Keep the variant explicit and report absent
  profiles. Never invent a package or contact a registry without configuration.

Use the develop workflow to create the selected application. When starting
without a reference checkout, read the exported rules and run discover and
context in that project before relying on hardware facts.

Commands use `codecraft <command>` from the selected repository or application root.
Use explicit paths when the terminal is in another directory.

For cloud inference, select an explicit standalone Skill by its documented operation. In the reference repository, docs/skill-inventory.json is generated from package contracts and release records. Read the selected SKILL.md and contract.json. Do not assume missing network, credential references, privacy decisions or resource bounds are satisfied. Peripheral interfaces remain hardware metadata.
