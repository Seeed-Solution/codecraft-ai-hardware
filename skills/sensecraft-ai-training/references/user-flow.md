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
  J -->|Yes| L["Show the live picture, then shoot continuously while prompting angle changes"]
  I --> M["Check images, labels or boxes and report usable counts"]
  L --> M
  M -->|Missing samples| F
  M -->|Collection complete| N{Training requested?}
  N -->|No| O["Keep the dataset local"]
  N -->|Yes| P{Agreed route}
  P -->|Watcher classification| W["Auto-train in local page when goals are met"]
  W --> Prev["Preview opens the camera and classifies continuously"]
  Prev --> Ask["Ask whether to save the model to SenseCraft (name, labels, device)"]
  Ask -->|Yes| Q
  Ask -->|No| O
  P -->|Image detection or reCamera classification| Q["Verify target, inputs and upload authorization"]
  R["Explicitly requested and confirmed text-only training"] --> Q
  Q --> S["Check auth; Device Flow only if needed"]
  S --> T["Submit the agreed cloud training or Watcher conversion and poll status"]
  T -->|done| U["Save to the private SenseCraft library; report model details"]
  T -->|error or timeout| V["Report status and model ID"]
  U --> X{Deploy to Watcher requested?}
  X -->|Yes| Y["Confirm Himax port and flash approval; agent downloads and flashes"]
  X -->|No| Z["Done; no website steps needed"]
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
- Share the local `collect-serve` URL before capture so the user can see the
  live picture and follow its angle prompts. The page has no operation
  buttons: the user only moves the object or camera, and the agent switches
  groups (`collect-select`) and starts/stops shooting (`collect-record`)
  from chat. Use `collect-record` for a
  continuous burst; do not take blind batches. After Watcher classification
  goals are met, the page auto-trains and opens `/preview.html`, which starts
  the camera and keeps inferring without another click. In that same update,
  ask whether to save the model to SenseCraft. Wait for the answer before
  login or conversion. Check saved
  boxes for every detection image. Do not open a browser for login without an
  explicit request. Watcher conversion sends the trained model and labeled
  photos; local training alone sends neither.
- "Save to SenseCraft" means convert, then `save` into the user's private
  model library, then report the model details. Do not send the user to the
  website's training history or deploy page. Deployment is done by the agent
  with `deploy-watcher` after port confirmation and flash approval.
