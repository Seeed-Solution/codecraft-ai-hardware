# SenseCraft AI training — user flow

For new datasets and training jobs, follow this order. For an existing job,
go directly to the requested operation. See [SKILL.md](../SKILL.md) for commands
and [api.md](api.md) for the training contracts.

```mermaid
flowchart TD
  A{Image source known?} -->|No| B["Ask: computer camera or device camera?<br/>Accept existing photos. Wait for the answer."]
  A -->|Yes| C["Clarify the desired result only if unclear"]
  B -->|Source chosen| C
  C --> D["Agent proposes labels or boxes, shots and counts"]
  D --> E["Check target support and agree on the plan"]
  E -->|Planning only| Stop["Stop before execution"]
  E -->|Proceed| Preview["Offer local photo preview with the agreed groups and counts"]
  Preview --> F{Selected source}
  F -->|Computer| G["Verify webcam and permission for local or browser capture"]
  F -->|Device| H["Verify device and transfer path; confirm Watcher Himax port before sampling"]
  F -->|Existing images| I["Inspect files and map them to the plan"]
  G --> J{Capture available?}
  H --> J
  J -->|No| K["Explain blocker and wait for user direction"]
  J -->|Yes| L["Coach one scene, wait for readiness, capture a batch"]
  I --> M["Check images, labels or boxes and report usable counts"]
  L --> M
  M -->|Missing samples| F
  M -->|Collection complete| N{Training requested?}
  N -->|No| O["Keep the dataset local"]
  N -->|Yes| P{Agreed route}
  P -->|Watcher classification| W["Auto-train in local page when goals are met"]
  W --> Prev["Open live preview page with camera or Watcher frames and class scores"]
  Prev -->|Conversion requested| Q
  Prev -->|Local only| O
  P -->|Image detection or reCamera classification| Q["Verify target, inputs and upload authorization"]
  R["Explicitly requested and confirmed text-only training"] --> Q
  Q --> S["Check auth; Device Flow only if needed"]
  S --> T["Submit the agreed cloud training or Watcher conversion and poll status"]
  T -->|done| U["Download model; deployment is separate"]
  T -->|error or timeout| V["Report status and model ID"]
```

## Conversation boundaries

- A deployment target is not a capture choice. Never combine the source
  question with authentication, links, class setup or training commands.
- For a cup project, after the source is known, clarify whether the user
  needs to know if a cup is present, which kind it is, or where it is.
  Design the groups or boxes from that answer. Always include an empty/other
  noise group for classification unless the user refuses. Avoid telling the
  user to place objects far away (e.g., 1 m+) on wide-angle cameras; judge
  visibility from the actual captured frames.
- Guide the next physical action only. The agent handles file organization,
  progress checks and supported training steps. Do not ask the user to
  complete an entire collection or training workflow and report back.
- Share the local `collect-serve` URL for requested photo review. After Watcher
  classification goals are met, the page auto-trains and opens `/preview.html`.
  Use `collect-select` to guide each batch. Watcher sampling writes directly to
  the agreed group. Check saved boxes for every detection image. Do not open a
  browser for login or collection without an explicit request. Watcher
  conversion sends the trained model and labeled photos; local training alone
  sends neither.
