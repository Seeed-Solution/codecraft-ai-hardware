# SenseCraft AI training — user flow

For new datasets and training jobs, follow this order. For an existing job,
go directly to the requested operation. See [SKILL.md](../SKILL.md) for commands
and [api.md](api.md) for the training contracts.

```mermaid
flowchart TD
  A{Image or sound source known?} -->|No| B["Ask: computer or device camera / microphone?<br/>Accept existing photos. Wait for the answer."]
  A -->|Yes| C["Clarify the desired result only if unclear"]
  B -->|Source chosen| C
  C --> D["Agent proposes labels or boxes, shots or sounds and counts"]
  D --> E["Check target support and agree on the plan"]
  E -->|Planning only| Stop["Stop before execution"]
  E -->|Proceed| Preview["Offer local photo preview with the agreed groups and counts"]
  Preview --> F{Selected source}
  F -->|Computer| G["Verify webcam or microphone and permission for browser capture"]
  F -->|Agent-generated| SYN["collect-synth fills the groups (detection images carry boxes)"]
  F -->|Web media| WEB["collect-web downloads Commons photos or sounds into the groups"]
  SYN --> M
  WEB --> M
  F -->|Device| H["Verify device, firmware and transfer path; confirm the serial port before sampling"]
  F -->|Existing images| I["Inspect files and map them to the plan"]
  G --> J{Capture available?}
  H --> FW{SenseCraft firmware for this task?}
  FW -->|Yes| J
  FW -->|No: firmware_required| FW2["Show flash-firmware plan; flash SenseCraft firmware after approval"]
  FW2 --> J
  J -->|No| K["Explain blocker and wait for user direction"]
  J -->|Yes| L["Show the live picture or waveform, then record continuously while prompting changes"]
  I --> M["Check images, sounds, labels or boxes and report usable counts"]
  L --> M
  M -->|Missing samples| F
  M -->|Detection batch stopped| AN["Agent at once looks at each photo and writes tight boxes (collect-annotate)"]
  AN --> RV["Page shows the boxes; user fixes or deletes wrong ones and adds missed ones"]
  RV --> N{Training requested?}
  M -->|Classification or sound complete| N
  N -->|No| O["Keep the dataset local"]
  N -->|Yes| P{Agreed route}
  P -->|Browser image or sound classification| W["Auto-train in local page when goals are met; tell the user it is training"]
  W --> Prev["Live preview classifies the camera or microphone continuously"]
  W --> Ask["Give the upload approval link (auth init --no-wait) with name, labels, device; pages show it too"]
  Ask -->|User approves the link| Q
  Ask -->|Ignored or declined| O
  P -->|Image detection or reCamera classification| Q["Verify target, inputs and upload authorization"]
  R["Explicitly requested and confirmed text-only training"] --> Q
  Q --> S["Check auth; Device Flow only if needed"]
  S --> T["Submit the agreed cloud training or browser-model conversion and poll status"]
  T -->|done| U["Save to the private SenseCraft library; report model details"]
  T -->|error or timeout| V["Report status and model ID"]
  U --> X{Deploy requested?}
  X -->|Serial device| Y["Show plan incl. firmware update; flash after approval"]
  X -->|reCamera| Y2["Open the device workspace with the model"]
  X -->|reCamera Pro| Y3["Local page hands the model to the device page"]
  X -->|No| Z["Done; no website steps needed"]
  Y --> T1["Device test page shows on-device results; user tries each target"]
  Y2 --> T1
  Y3 --> T1
```

## Conversation boundaries

- A deployment target is not a capture choice. Never combine the source
  question with authentication, links, class setup or training commands.
- Every enumerable step (source, desired result, plan agreement, ready to
  record, stop/continue batch, boxes reviewed, preview result, source switch,
  firmware flash, upload, deploy, plan/address/destructive confirmation) is a
  structured clickable question (`AskQuestion` in Grok Build), never a prose
  list or "reply 1" / "tell me when done"; one decision per question, options
  in the user's language. Put the plan summary, local URL, full
  `verification_url` + code, or deploy plan directly inside the question
  `prompt` so it is never hidden when preceding text collapses.
- Open local pages (`collect-serve`, `/preview.html`, `device-preview`,
  reCamera Pro deploy page) automatically: built-in browser first, otherwise
  system default browser, and still include the URL in the question `prompt`.
  For browser classification, always open `/preview.html` after local
  training finishes and let the user verify the preview before offering
  upload or deploy.
- For a cup project, after the source is known, clarify whether the user
  needs to know if a cup is present, which kind it is, or where it is.
  Design the groups or boxes from that answer. On Watcher, Grove Vision AI V2
  and A1102, presence of an object uses agent-drawn boxes so the model does
  not learn the background. Sound models always start
  with a Background Noise group. Always include an empty/other
  noise group for classification unless the user refuses. Avoid telling the
  user to place objects far away (e.g., 1 m+) on wide-angle cameras; judge
  visibility from the actual captured frames.
- Guide the next physical action only. The agent handles file organization,
  progress checks and supported training steps. Do not ask the user to
  complete an entire collection or training workflow and report back.
- The agent does the file and label work itself and the user only checks it:
  it deletes unusable or duplicate frames (with their sidecars), and for
  detection it looks at every photo and writes the boxes with
  `collect-annotate` (fractions converted to pixels and validated). The user
  then only reviews those boxes on the page, fixing or deleting wrong ones
  and adding missed ones. Never ask the user to draw the first box.
- Share the local `collect-serve` URL before capture so the user can see the
  live picture or waveform and follow its prompts. The page has no operation
  buttons: the user only moves the object or camera, and the agent switches
  groups (`collect-select`) and starts/stops shooting (`collect-record`)
  from chat. Use `collect-record` for a
  continuous burst; do not take blind batches. After browser classification
  goals are met, the page auto-trains; image pages open `/preview.html` and
  sound pages show live scores, without another click. When the last group
  is complete, tell the user the page is training automatically and give the
  upload approval link in that same message; approving it is the consent to
  upload, ignoring it keeps everything local. Check saved
  boxes for every detection image. Do not open a browser for login without an
  explicit request. Browser-model conversion sends the trained model and the
  labeled photos or sound samples; local training alone sends neither.
- "Save to SenseCraft" means convert, then `save` into the user's private
  model library, then report the model details. Do not send the user to the
  website's training history or deploy page. Deployment is done by the agent
  with `deploy`: serial devices after port confirmation and approval of the
  flash plan (firmware updates need their own approval), reCamera through its
  workspace page, reCamera Pro through the local deploy page. Every deploy
  ends on a test page with the device's own results, so tell the user what
  to try there.
- Synthetic samples (`collect-synth`) and web media (`collect-web`) are
  supplementary sources that fill the same group folders. Report them as
  such: synthetic data teaches only a simple silhouette or timbre, and web
  media keeps its authors' rights. Real captures stay preferred whenever
  available. Web detection photos still need agent-drawn boxes.
- When the device does not run the SenseCraft firmware the task needs,
  collection and deploy cannot work. Offer to install it from SenseCraft with
  `flash-firmware` (plan first, then flash after approval); never erase the
  chip or ask the user to find firmware themselves.
