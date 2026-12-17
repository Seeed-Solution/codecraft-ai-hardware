---
name: sensecraft-ai-training
description: >-
  Guide SenseCraft AI dataset collection and recognition, detection or
  classification training. Ask which camera to use first, design labels from
  the user's goal, then coach one batch at a time. Use for SenseCraft AI
  training requests, including sensecraft.seeed.cc/ai/training.
---

# SenseCraft AI Training

Read [the user flow](references/user-flow.md) before planning or executing.
Guide the conversation in the user's language. Keep task selection, label
design, file organization and training with the agent.

## 1. Choose the image source first

For a new image dataset or model, if the source is unknown, ask **only**
whether to use the computer webcam or the device camera (name the user's
device when known). Mention that existing photos can also be used. **End the
turn.** Do not log in, start a server, access a camera, open a page, or
choose labels or a training method yet.

- Owning, connecting or targeting a Watcher does not select its camera.
  Reuse an explicit choice or supplied dataset. If the user changes the
  source, stop the previous capture and keep the target and confirmed goal.
- After the plan is agreed, offer a local preview so the user can see the
  photos. Do not open a browser or hand off to Console without an explicit
  request. A camera choice or login approval is not a request to open a page.
  Do not edit the Skill to work around a missing capability.
- Skip collection for status/download, or for explicitly requested and
  confirmed text-only training. Never substitute `detect-quick` for missing
  images, unsupported capture or failed training.

## 2. Design the dataset from the desired result

Use the stated goal. If ambiguous, ask one practical question about what the
device should report, not which algorithm or classes the user wants. A request
to recognize a cup alone does not settle whether to report presence, distinguish
kinds of cups, or locate each cup.

- **Presence:** propose target-present and target-absent (empty/other) groups.
  The absent group is required noise data: same backgrounds plus lookalikes
  without the target. Do not drop it unless the user explicitly refuses.
- **Distinguishing types:** one label per requested class, **plus** an
  empty/other noise group whenever the device must reject unrelated scenes.
  Do not drop that noise group without an explicit user decision.
- **Location or count:** plan object boxes, not a background class. The image
  detection command handles one object class. Do not silently merge classes.

Explain the proposed groups, what goes into each and how many usable images
are needed, in everyday language. Check the target's training support before
collecting. Get agreement on the plan, then wait for readiness to capture.
Respect planning-only requests. Do not force a different task to fit the CLI.

**Framing (especially Watcher):** the camera is wide-angle, so objects look
much smaller than expected. Do not tell the user to place the target far away
(e.g., 1 m or beyond) where it becomes tiny or unreadable. Inspect the actual
captured photo and ask the user to move closer if the subject is too small,
without fixing a rigid frame ratio.

## 3. Coach one batch at a time

Run commands from the installed Skill root. Use a private Python 3.12
environment with `python3 -m pip install Pillow==13.0.0` for images. Only
Watcher serial capture also needs `python3 -m pip install pyserial==3.5`.
Keep photos and model files in the approved private `WORKDIR`.

- **Computer:** identify the selected local webcam and an available native
  capture tool (such as FFmpeg). Use it after permission; verify a sample
  frame from the intended camera before recording a batch.
- **Device:** verify the device, connection and a supported way to retrieve
  image bytes from its current firmware. Check device references and local
  tools yourself; do not ask a beginner to identify a protocol or driver.
  A serial port or capture log is not an image. Never assume USB webcam
  support, flash firmware or switch cameras on the user's behalf.
- **Existing photos:** inspect the supplied files locally and map them to the
  plan. Request only missing or unusable shots.

If the selected source is inaccessible, say exactly what is missing and ask
for one action or observable detail, such as the version shown on the device.
If no direct path is available, pause and ask whether to use another source.
Never switch without the user's answer.

### Local photo preview

After agreement, use `collect-serve` for preview, Watcher sampling, box
annotation or Watcher classification. Set `SOURCE` (`computer`, `device` or
`files`), `TASK` (`classification` or `detection`), deployment `DEVICE_ID`
and `GOAL` from the plan. Build `GROUPS_ARGS` as a shell array with one
`--group` and its name per label, in order. Detection uses one object group.
Do not ask the user to design or create groups. Set `PAGE_LANG` to `zh` when the
user writes in Chinese and `en` otherwise, so the collection and preview pages
use the user's language.

```bash
python3 scripts/train_cli.py collect-serve --source "$SOURCE" --task "$TASK" --device "$DEVICE_ID" --dataset-dir "$WORKDIR/dataset" "${GROUPS_ARGS[@]}" --goal "$GOAL" --lang "$PAGE_LANG"
```

Share the collection URL before saving a batch. The user must watch the live
picture on that page; do not capture blindly. Do not open a browser for login
without an explicit request. `--goal` is the photo count per group. Select the
current `LABEL` with
`python3 scripts/train_cli.py collect-select --dataset-dir "$WORKDIR/dataset" --group "$LABEL"`.
For Watcher, pass the confirmed Himax port to the same server so it keeps one
serial session and shows the live picture:

```bash
python3 scripts/train_cli.py collect-serve --source device --task "$TASK" --device "$DEVICE_ID" --dataset-dir "$WORKDIR/dataset" --himax-port "$PORT" "${GROUPS_ARGS[@]}" --goal "$GOAL" --lang "$PAGE_LANG"
```

The page is a view only: it has no buttons for shooting, grouping, importing,
training or deleting, so nothing on it can fight your chat guidance. The
computer camera starts by itself; for existing photos copy the files into the
group folders yourself. Tell the user to only move the object or camera as
the page prompts. When the user can see the picture, record continuously into
the current group with `collect-record` (computer and device sources alike).
The page tells them to turn, tilt, and move while it skips duplicate frames.

```bash
python3 scripts/train_cli.py collect-record --dataset-dir "$WORKDIR/dataset" --group "$LABEL" --on
```

Stop with `--off` when the group reaches its goal or the user asks to stop.
Do not run `capture-watcher` during this live session; it would open the same
port again and reset the camera.

Existing JPEG/PNG files in those folders appear automatically, and browser
shots are saved there too, so no ZIP handoff is needed. Keep coaching
in chat. For detection, review each image, draw and save a tight box around
every instance in the preview, or use verified existing annotations. Never
invent boxes to pass validation.

Give one concrete direction, then keep shooting while the page prompts the next
angle. Check saved files for usable frames, duplicates, framing and variation.
Report accepted/needed counts before switching groups.
Organize the files and verify labels or boxes yourself. Never count placeholder
images or a user's acknowledgement as verified samples. For collection only,
stop here without login or upload.

When every agreed group reaches `--goal` on a Watcher classification page,
the page **auto-starts** browser training, then opens `/preview.html`. That page
starts the device or computer camera by itself and keeps classifying each new
frame. Keep `collect-serve` running. Share the preview URL if it is not already
open. Do not ask the user to click Train or Start preview.

As soon as the preview is available, ask whether to **save the model to
SenseCraft** (one question). Explain that this converts it for the device,
stores it privately in the user's SenseCraft model library and lets the agent
flash it later, and that the model and labeled photos are sent. Show the
proposed model name, labels and target device. **End the turn and wait.** Do
not log in or upload before the user agrees.

## 4. Train only the agreed task

Use [the API reference](references/api.md) for device IDs and payloads.
The capture camera does not change the deployment target. Watcher is `37`,
not Grove Vision AI V2 (`36`). Choose **one** supported route:

- Watcher classification (`37`, framework 1): local collection page trains with
  TFJS (auto when goals are met, or **Train Watcher in browser**). Aim for 20
  varied photos per group including the noise group; at least two groups and
  two distinct photos each are required. Then use live `/preview.html`. After
  the user can see results, ask whether to save to SenseCraft. Saving runs
  `convert-watcher` (sends **both the model and the labeled photos**) and then
  `save`. If the user declines, stop.
- `detect-images` (framework 5): cloud detection for Watcher, Grove Vision AI
  V2 or A1102. Use the annotated collection or `--data-json` with at least
  10 unique images and verified object boxes.
- `classify-recamera` (framework 11): reCamera (`40`) only, at least two
  class folders with 20 or more usable images each.
- Other classification targets are not implemented here. Explain this before
  collection; never substitute detection or a different device.
- `detect-quick` (framework 3): only after explicit confirmation of text-only
  training without photos. State that no user images will be used.

For cloud image training, run the selected command with `--check-only`
instead of `--wait` before login. Confirm the target, reviewed dataset and
authorization to upload and train or convert. `OBJECT` is the agreed object label.

1. **Authenticate only when needed for a cloud operation.**
   ```bash
   python3 scripts/train_cli.py auth status
   ```
   If missing/expired:
   ```bash
   python3 scripts/train_cli.py auth init --no-wait
   ```
   Show only `verification_url` unchanged for Device Flow approval; do not
   open it automatically. **End the turn.** After approval, use the pending
   device code locally:
   ```bash
   python3 scripts/train_cli.py auth init --resume
   python3 scripts/train_cli.py auth status
   ```
   Never ask for passwords or expose tokens. The Device Flow JWT is stored
   under `~/.config/sensecraft-ai-training/` or `SENSECRAFT_AI_TRAINING_CONFIG`.
   Neither a sensecraft-cli Access Key nor a gadgets-cloud DeviceKey authorizes training.
2. **Submit only the selected command.**
   - Watcher classification conversion after successful local training:
     ```bash
     python3 scripts/train_cli.py convert-watcher --dir "$WORKDIR/dataset" --confirm-upload --wait
     ```
   - Detection with verified annotations:
     ```bash
     python3 scripts/train_cli.py detect-images --prompt "$OBJECT" --dir "$WORKDIR/dataset" --device "$DEVICE_ID" --wait
     ```
   - Detection quick (consent only):
     ```bash
     python3 scripts/train_cli.py detect-quick --prompt "$OBJECT" --device "$DEVICE_ID" --confirm-text-only --wait
     ```
   - reCamera classification (≥20 images/class):
     ```bash
     python3 scripts/train_cli.py classify-recamera --dir "$WORKDIR/dataset" --wait
     ```
3. **Save to SenseCraft only after `done`**, using the returned `MODEL_ID`.
   This is part of the approved save; do not ask again. `NAME` is a short
   everyday name (at most 64 characters, e.g. "White cup check"). `FRAMEWORK`
   and `DEVICE_ID` are the values used for the job. For a collection, pass
   `--dir` so labels keep the trained order; otherwise repeat `--label`.
   ```bash
   python3 scripts/train_cli.py save --model-id "$MODEL_ID" --device "$DEVICE_ID" --framework "$FRAMEWORK" --name "$NAME" --dir "$WORKDIR/dataset" --confirm-save
   ```
   Report the model details from the output in plain language: name,
   description, labels in order, task, target device, format and precision,
   version, private visibility, `saved_model_id`, and the validation result.
   It is saved in the user's library; the user does not need the website.
   Do not tell the user to find, deploy or download the model on the website
   unless they ask how to view it there.
4. **Deploy (Watcher)** only when the user asks to put the model on the
   device, or accepts your one-line offer after saving. Flashing is a device
   write: confirm the Watcher and its Himax `PORT` (USB `1A86:55D2`) and get
   explicit approval for this flash. Stop any `collect-serve` session holding
   the port first. Show the plan without writing:
   ```bash
   python3 scripts/train_cli.py deploy-watcher --saved-id "$SAVED_ID" --port "$PORT"
   ```
   After approval, download from SenseCraft and flash the model partition:
   ```bash
   python3 scripts/train_cli.py deploy-watcher --saved-id "$SAVED_ID" --port "$PORT" --confirm-flash
   ```
   It writes only the model partition and model info. It does not erase the
   chip or update firmware. Report the firmware version and the model ID,
   name and labels the device reports. Do not claim recognition works until
   the user observes it. If flashing fails, ask the user to replug USB before
   one retry. Other targets: `download --model-id "$MODEL_ID" --out "$WORKDIR/model.bin"`
   only; flashing them is not implemented here.

Report the actual status and model ID. For Watcher report the local validation
result; for reCamera use `python3 scripts/train_cli.py metrics --model-id "$MODEL_ID"`.
Report missing metrics as unavailable. A completed job does not establish
recognition accuracy or deployment. Confirm `stop`, `delete` and device
writes separately. For 11101/11102 repeat Device Flow, never scrape cookies.
If concurrency remaining is zero, wait for an active job before submitting.
