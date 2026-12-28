---
name: sensecraft-ai-training
description: >-
  Guide SenseCraft AI dataset collection, image or sound classification and
  object detection training, saving to the model library, deployment to
  SenseCraft devices with an on-device test page, and installing SenseCraft
  firmware on devices that run other firmware. Ask which camera or microphone to use first, design
  labels from the user's goal, then coach one batch at a time. Use for
  SenseCraft AI training requests, including sensecraft.seeed.cc/ai/training.
---

# SenseCraft AI Training

Read [the user flow](references/user-flow.md) before planning or executing.
Guide the conversation in the user's language. Keep task selection, label
design, file organization and training with the agent.

**Choices are clickable and self-contained, never collapsed prose.** Whenever
the next step has enumerable options — capture source, what the device should
report, plan agreement, ready to record / camera visible, stop or continue a
batch, boxes reviewed, switching source, flashing firmware, preview result,
uploading (both when already signed in and after giving an approval link),
text-only training, deploying, deploy/firmware plan approval, default device
address, stopping or deleting a job — present it with the host's structured
question tool (`AskQuestion` in Grok Build; the equivalent multiple-choice UI
in other clients), not as a numbered or bulleted list in a paragraph and
never as "reply 1/2/3" or "tell me when done". **Put everything the user must
read before deciding — the proposed plan summary, local page URL, full
`verification_url` + user code, or firmware/deploy plan — directly inside the
question `prompt`**, because the client may collapse assistant text emitted
before the question UI. Give 2-4 short options in the user's language,
recommended or most likely first, one decision per question. End the turn on
the question; do not also continue with commands. Use plain text only when
the client has no structured question tool. Free-form input is only for open
values (a file path, custom label/model name, or unstructured symptom
description).

**Open local pages automatically.** Whenever you start a local page
(`collect-serve`, `/preview.html`, `device-preview`, or the reCamera Pro
deploy page), open its URL immediately: use the host's built-in browser first
(e.g. `cursor-ide-browser` `browser_navigate` when available), otherwise open
it in the system default browser (`open` on macOS, `xdg-open` on Linux,
`start` on Windows), and still include the URL inside the question `prompt`.
Never auto-open SenseCraft login/Console pages; put `verification_url` inside
the question `prompt` so the user clicks it themselves.

## 1. Choose the source first

For a new image dataset or model, if the source is unknown, ask it as one
structured question and nothing else (no labels, plan or commands) with
these options, naming the user's device when known: its camera; the
computer webcam; "I have photos" (existing photos); "You generate/fetch
them" (synthetic or web samples). For a sound model, ask the same with the
device microphone (XIAO ESP32S3 Sense or ReSpeaker; reCamera Pro uses the
computer microphone), the computer microphone, existing recordings, and
synthetic/web sounds. **End the turn.** Do not log in, start a server,
access a camera or microphone, open a page, or choose labels or a training
method yet.

- Owning, connecting or targeting a Watcher does not select its camera.
  Reuse an explicit choice or supplied dataset. If the user changes the
  source, stop the previous capture and keep the target and confirmed goal.
- After the plan is agreed, start and automatically open the local collection
  page (built-in browser first, otherwise default browser) so the user can
  see the photos. Never hand off to Console or auto-open login pages. Do not
  edit the Skill to work around a missing capability.
- Skip collection for status/download, or for explicitly requested and
  confirmed text-only training. Never substitute `detect-quick` for missing
  images, unsupported capture or failed training.

## 2. Design the dataset from the desired result

Use the stated goal. If ambiguous, ask one structured question about what
the device should report, not which algorithm or classes the user wants,
with options: whether the target is present; which kind it is; where it is
or how many there are. A request to recognize a cup alone does not settle
that choice.

- **Presence of an object** on a detection-capable camera (Watcher `37`,
  Grove Vision AI V2 `36`, A1102 `41`): plan object boxes (`detect-images`).
  A box teaches the object itself, so the model still works on new
  backgrounds; a whole-image classifier tends to learn the desk or room
  instead. Tell the user that you draw every box and they only check them.
  Use classification for whole-scene states (door open/closed, light on/off)
  or when the user explicitly chooses it.
- **Presence (classification):** propose target-present and target-absent
  (empty/other) groups. The absent group is required noise data: same
  backgrounds plus lookalikes without the target, and photos of the target on
  several different backgrounds. Do not drop it unless the user explicitly
  refuses.
- **Distinguishing types:** one label per requested class, **plus** an
  empty/other noise group whenever the device must reject unrelated scenes.
  Do not drop that noise group without an explicit user decision.
- **Location or count:** plan object boxes, not a background class. The image
  detection command handles one object class. Do not silently merge classes.
- **Sounds:** one group per sound to recognize. A Background Noise group is
  always added first (at least 20 one-second samples of the quiet room and
  everyday noise); each sound needs 8-30 samples, at most 6 groups in total.
  Sound names use English letters, digits and spaces and do not start with a
  digit.

Explain the proposed groups, what goes into each and how many usable images
are needed, in everyday language. Check the target's training support before
collecting. Get agreement with a structured question (start as planned /
adjust the groups / stop here), then wait for readiness to capture.
Respect planning-only requests. Do not force a different task to fit the CLI.

**Framing (especially Watcher):** the camera is wide-angle, so objects look
much smaller than expected. Do not tell the user to place the target far away
(e.g., 1 m or beyond) where it becomes tiny or unreadable. Inspect the actual
captured photo and ask the user to move closer if the subject is too small,
without fixing a rigid frame ratio.

## 3. Coach one batch at a time

Run commands from the installed Skill root. Use a private Python 3.12
environment with `python3 -m pip install Pillow==13.0.0` for images and sound
covers. Device capture and flashing (Watcher, Grove Vision AI V2, A1102, XIAO
ESP32S3 Sense, ReSpeaker) also need `python3 -m pip install pyserial==3.5`;
flashing XIAO ESP32S3 Sense or ReSpeaker also needs
`python3 -m pip install esptool==4.8.1`. Keep samples and model files in the
approved private `WORKDIR`.

- **Computer:** identify the selected local webcam and an available native
  capture tool (such as FFmpeg). Use it after permission; verify a sample
  frame from the intended camera before recording a batch.
- **Device:** verify the device, connection and a supported way to retrieve
  image bytes from its current firmware. Check device references and local
  tools yourself; do not ask a beginner to identify a protocol or driver.
  A serial port or capture log is not an image. Never assume USB webcam
  support or switch cameras on the user's behalf; firmware is written only
  through the approved `flash-firmware` or `deploy` steps below.
- **Existing photos:** inspect the supplied files locally and map them to the
  plan. Request only missing or unusable shots.

If the selected source is inaccessible, say exactly what is missing and ask
for one action or observable detail, such as the version shown on the device.
If no direct path is available, pause and ask with a structured question
which other source to use (computer camera/microphone, existing files,
agent-generated or web samples, stop here). Never switch without the
user's answer.

### Local photo preview

After agreement, use `collect-serve` for preview, device sampling, box
annotation and browser image or sound classification. Set `SOURCE`
(`computer`, `device` or `files`), `TASK` (`classification`, `detection` or
`audio`), deployment `DEVICE_ID` and `GOAL` from the plan. For `audio`, do not
list Background Noise; the server adds it first with a goal of at least 20. Build `GROUPS_ARGS` as a shell array with one
`--group` and its name per label, in order. Detection uses one object group.
Do not ask the user to design or create groups. Set `PAGE_LANG` to `zh` when the
user writes in Chinese and `en` otherwise, so the collection and preview pages
use the user's language.

```bash
python3 scripts/train_cli.py collect-serve --source "$SOURCE" --task "$TASK" --device "$DEVICE_ID" --dataset-dir "$WORKDIR/dataset" "${GROUPS_ARGS[@]}" --goal "$GOAL" --lang "$PAGE_LANG"
```

Open the collection URL immediately (built-in browser first, otherwise
default browser) and include it in the structured question `prompt` before
saving a batch. The user must watch the live picture on that page; do not
capture blindly. Do not auto-open login pages. `--goal` is the photo or
sound-sample count per group. Select the current `LABEL` with
`python3 scripts/train_cli.py collect-select --dataset-dir "$WORKDIR/dataset" --group "$LABEL"`.
For a device camera (Watcher, Grove Vision AI V2, A1102, XIAO ESP32S3 Sense)
or device microphone (XIAO ESP32S3 Sense with sound firmware, ReSpeaker),
confirm its serial `PORT` and pass it to the same server so it keeps one serial
session and shows the live picture or waveform:

```bash
python3 scripts/train_cli.py collect-serve --source device --task "$TASK" --device "$DEVICE_ID" --dataset-dir "$WORKDIR/dataset" --device-port "$PORT" "${GROUPS_ARGS[@]}" --goal "$GOAL" --lang "$PAGE_LANG"
```

The server checks the port's USB identity and the running firmware. When the
device does not answer as SenseCraft firmware, or a XIAO runs the firmware of
the other task (camera or sound), the server stops using the port, the page
asks the user to follow the chat, and stderr (or `/collection` `live.firmware`)
reports `firmware_required`. `capture-device` exits with the same
`firmware_required` and the `flash-firmware` command to run.

### Install SenseCraft firmware

When `firmware_required` appears, or the user says the device runs other
firmware, install the SenseCraft firmware for that device from SenseCraft.
It replaces the device application; the chip is never erased. Show the plan:

```bash
python3 scripts/train_cli.py flash-firmware --device "$DEVICE_ID" --port "$PORT" --task "$FW_TASK"
```

`FW_TASK` is `image` or `audio` (from `firmware_required.task`; it only
matters for XIAO ESP32S3 Sense, ReSpeaker is always `audio`). If it reports
`up_to_date`, nothing is needed. Otherwise explain the update and ask with a
structured question (flash it now / not now); only after agreement run it
with `--confirm-flash`. During a collection add
`--dataset-dir "$WORKDIR/dataset"` so the running page picks the device up
again; do not stop `collect-serve`. If the XIAO or ReSpeaker port no longer
matches or esptool cannot connect, ask the user to hold BOOT while
replugging USB, then retry once. If the firmware cannot be fetched, say so
and stop.

The page is a view only: it has no buttons for shooting, grouping, importing,
training or deleting, so nothing on it can fight your chat guidance. The
computer camera or microphone starts by itself; for existing photos copy the files into the
group folders yourself. After sharing the URL, ask with a structured
question whether the live view is visible and ready to record (start
recording / cannot see the camera / switch source). Tell the user to only
move the object or camera as the page prompts. When ready, record
continuously into the current group with `collect-record` (computer and
device sources alike), then ask with a structured question when to stop
(stop and check / keep recording). The page tells them to turn, tilt, and
move while it skips duplicate frames.

```bash
python3 scripts/train_cli.py collect-record --dataset-dir "$WORKDIR/dataset" --group "$LABEL" --on
```

Stop with `--off` when the group reaches its goal or the user asks to stop.
For sounds, each second of recording becomes one sample; ask the user to make
the sound repeatedly at different distances and loudness, and to stay quiet
or keep normal room noise for Background Noise. Do not run `capture-device`
during this live session; it would open the same port again and reset the
device. Without a page, `capture-device --port "$PORT" --confirm-device
--dataset-dir "$WORKDIR/dataset" --group "$LABEL" --count N` saves N photos or
one-second sound samples from a device collection.

Existing JPEG/PNG files in those folders appear automatically, and browser
shots are saved there too, so no ZIP handoff is needed. Two more sources
fill the same folders (a collection plan must exist first; start
`collect-serve` with `--source files` and stop it, or keep it running):

- **Synthetic** (`collect-synth`): program-drawn shapes or the group name
  rendered as text for images — detection images get exact boxes — and
  simple pitched, swept, knocked or buzzing sounds plus room noise for
  audio. Use `--count` and `--seed` (same seed reproduces the same samples).
  Synthetic samples only supplement real captures: they teach a simple
  silhouette or timbre, so keep real photos or recordings as the majority
  whenever the user can provide them.
  ```bash
  python3 scripts/train_cli.py collect-synth --dataset-dir "$WORKDIR/dataset" --group "$LABEL" --count 10 --seed 3
  ```
- **Web media** (`collect-web`): downloads up to `--count` Wikimedia
  Commons photos or recordings matching `--query` (default: the group
  name). Photos are orientation-normalized, converted and deduplicated
  against the dataset. Recordings (WAV directly, other formats via ffmpeg
  when installed) are cut into one-second 44.1 kHz samples, peak-normalized
  and deduplicated the same way. Detection photos fetched this way have no
  boxes: run the same `collect-annotate` drawing step for them. Rights stay
  with the authors; use web media for the user's own training only.
  ```bash
  python3 scripts/train_cli.py collect-web --dataset-dir "$WORKDIR/dataset" --group "$LABEL" --query "$QUERY" --count 20
  ```

Keep coaching
in chat. Handle the files yourself: delete unusable frames (blurry,
duplicated, target out of frame) together with their `.boxes.json` sidecars,
and never count them as samples.

For **detection** you draw the boxes; the user only checks them. Run these
steps by yourself, without being asked, right after every batch stops
(`collect-record --off`), after `collect-web`, and when existing or earlier
photos are reused for detection. Never leave a photo unboxed for the user to
draw:

1. List the photos and their current boxes:
   ```bash
   python3 scripts/train_cli.py collect-annotate --dataset-dir "$WORKDIR/dataset" --check-only
   ```
2. Open every listed photo yourself. For each image, estimate one tight box
   per instance as fractions of the image width and height (`x`, `y`,
   `width`, `height`, each 0-1), then write them all at once:
   ```bash
   python3 scripts/train_cli.py collect-annotate --dataset-dir "$WORKDIR/dataset" --boxes "$WORKDIR/boxes.json"
   ```
   The file holds `[{"image": "name.jpg", "rects": [{"x": 0.1, "y": 0.2, "width": 0.5, "height": 0.4}]}]`.
   It converts fractions to pixels, validates every box, and saves the same
   sidecars the page uses; rerunning replaces your earlier boxes.
3. Ask the user to open the photos on the page and only fix, move or delete
   wrong boxes and add missed ones, with a structured question (boxes look
   good, continue / I edited boxes, re-check / shoot more photos). Report the
   counts from the missing list; images still listed there have no box yet.

Never invent boxes on photos you have not looked at, and never pass a photo
you judge unusable: say so in chat and shoot another frame instead. A box is
verified only by your own look at the image plus the user's check.

Give one concrete direction, then keep shooting while the page prompts the next
angle. Check saved files for usable frames, duplicates, framing and variation.
Report accepted/needed counts before switching groups.
Organize the files and verify labels or boxes yourself. Never count placeholder
images or a user's acknowledgement as verified samples. For collection only,
stop here without login or upload.

When every agreed group reaches `--goal` on a browser classification page,
the page **auto-starts** browser training and shows a "training
automatically" notice with its progress. Image pages then open
`/preview.html`, which starts the device or computer camera by itself and keeps
classifying each new frame. Sound pages show live scores below the waveform
from the same microphone. Keep `collect-serve` running. Do not ask the user to
click Train or Start preview.

Wait for local training to finish (poll `/collection` until `trained: true`),
then **open `/preview.html` automatically** (built-in browser first, otherwise
default browser; for sound, keep the sound page open) so the user can test
live recognition first. Present a structured question whose `prompt` includes
the preview URL, validation accuracy, labels, and target device, asking how
the preview looks (looks good, upload to SenseCraft / needs more samples or
retraining / keep local only). **Do not ask to upload or deploy before the
user has seen the preview.**

Only after the user confirms the preview is good and chooses to upload:

1. Run `auth status`. If authorization is missing or expired, run
   `auth init --no-wait` while `collect-serve` is running. The collection and
   preview pages then show an "Authorize upload" card with the same link.
2. Present a structured question whose `prompt` contains the **full
   `verification_url` unchanged** (and `user_code`), what will be uploaded
   (model + labeled photos or sound samples to the user's private SenseCraft
   model library for later deployment), and the proposed model name, labels
   and target device, with options (I authorized, upload now / keep it local
   only). **End the turn.** Opening the link and approving it is the consent
   to upload.
3. When the user picks upload, run `auth init --resume`; on success run the
   saving steps below without asking again. If the user picks local only, or
   the link expired before approval, do not upload; offer a new link only
   when the user asks to upload.

If authorization is already valid when the user chooses to upload after
preview, run the saving steps directly without another login step. For cloud
detection (`detect-images`, which has no local browser preview before cloud
training), put the collection URL and — if login is needed — the full
`verification_url` directly inside the box-review question `prompt` so the
user can review boxes and approve upload in one place.

## 4. Train only the agreed task

Use [the API reference](references/api.md) for device IDs and payloads.
The capture camera does not change the deployment target. Watcher is `37`,
not Grove Vision AI V2 (`36`). Choose **one** supported route:

- Browser image classification (`32` XIAO ESP32S3 Sense, `36` Grove Vision AI
  V2, `37` Watcher, `41` A1102, `53` reCamera Pro; framework 1): local
  collection page trains with TFJS (auto when goals are met). Aim for 20 varied
  photos per group including the noise group; at least two groups and two
  distinct photos each are required. Then use live `/preview.html`, offering
  the upload approval link as described above. Saving runs
  `convert-browser` (sends **both the model and the labeled photos**, using the
  planned `device_type`) and then `save`. If the user declines, stop.
- Browser sound classification (`32` XIAO ESP32S3 Sense, `52` ReSpeaker, `53`
  reCamera Pro; framework 7): `collect-serve --task audio` records one-second
  samples and trains in the page when goals are met, then shows live scores.
  Saving runs `convert-browser` (sends **the model and the recorded sound
  samples**) and then `save` with framework `7`.
- `detect-images` (framework 5): cloud detection for Watcher, Grove Vision AI
  V2 or A1102. Use the annotated collection or `--data-json` with at least
  10 unique images and verified object boxes.
- `classify-recamera` (framework 11): reCamera (`40`) only, at least two
  class folders with 20 or more usable images each.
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
   - Browser image or sound classification conversion after successful local
     training (check first with `--check-only` instead of `--confirm-upload`):
     ```bash
     python3 scripts/train_cli.py convert-browser --dir "$WORKDIR/dataset" --confirm-upload --wait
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
4. **Deploy** only when the user asks to put the model on the device, or
   accepts your one-line offer after saving (ask that offer as a structured
   question, not prose). Every route first prints a plan and writes
   nothing; run the confirmed form only after the user approves that plan
   (deploy now / not now, as a structured question).
   - **Serial devices** (Watcher `37`, Grove Vision AI V2 `36`, A1102 `41`,
     XIAO ESP32S3 Sense `32`, ReSpeaker `52`): flashing is a device write.
     Confirm the device and its serial `PORT`, and stop any `collect-serve`
     session holding it. Show the plan:
     ```bash
     python3 scripts/train_cli.py deploy --device "$DEVICE_ID" --saved-id "$SAVED_ID" --port "$PORT"
     ```
     The plan reports the running firmware and whether the matching
     SenseCraft firmware must be installed first (no SenseCraft firmware,
     outdated firmware, or XIAO switching between camera and sound firmware).
     Explain any firmware
     update; it replaces the device application. If the device already runs
     this model and version, it reports `already_running` and writes nothing.
     After approval:
     ```bash
     python3 scripts/train_cli.py deploy --device "$DEVICE_ID" --saved-id "$SAVED_ID" --port "$PORT" --confirm-flash
     ```
     Add `--allow-firmware-update` only when the plan has a firmware update
     and the user agreed to it; without it the command refuses. Grove, A1102
     and Watcher are written over the bootloader (Xmodem), XIAO and ReSpeaker
     with esptool. Only the firmware and model regions are written; the chip
     is never erased. If esptool cannot connect, ask the user to hold BOOT
     while replugging USB, then retry once.
     After a successful deploy (or `already_running`) the command opens a
     local device test page in the browser and keeps the serial session for
     `--preview-minutes` (default 20): it shows the device camera with boxes
     and scores, or the sound scores and level, straight from the model on
     the device. Run it in the background, pass `--lang "$PAGE_LANG"`, and
     tell the user to try each target in front of the device and read the
     results. Stop it before any other command uses the port. Reopen it later
     with `device-preview --device "$DEVICE_ID" --port "$PORT" --task "$FW_TASK"
     --lang "$PAGE_LANG"`; `--no-preview` skips it.
   - **reCamera** (`40`): the model is installed from the device's own
     workspace page. Confirm the address (USB default `192.168.42.1`), then
     open it with the training job (`--model-id`) or a saved model
     (`--saved-id`):
     ```bash
     python3 scripts/train_cli.py deploy --device 40 --model-id "$MODEL_ID" --ip "$IP" --confirm-open
     ```
     The opened URL carries the user's session; never print or paste it.
     The user finishes the deployment in that page and tests the model in
     its live preview.
   - **reCamera Pro** (`53`): confirm the device address, then run with
     `--confirm-deploy`. It serves a local page; share its URL and ask the
     user to click Deploy there, which opens the device page (log in there if
     asked) and hands over the model. Image models install as RKNN and
     enable inference; sound models install as an AcousticsLab workspace.
     That device tab then shows the live results and is the test page; the
     output names it in `device_test_page`. Tell the user to test there.
     ```bash
     python3 scripts/train_cli.py deploy --device 53 --saved-id "$SAVED_ID" --ip "$IP" --confirm-deploy --lang "$PAGE_LANG"
     ```
   Report what the device reports (firmware version, model ID, name and
   labels, or the deploy page result), then guide the test on the device
   test page. Do not claim recognition works until the user observes it. Other uses: `download --model-id "$MODEL_ID" --out
   "$WORKDIR/model.bin"`.

Report the actual status and model ID. For browser training report the local
validation result; for reCamera use
`python3 scripts/train_cli.py metrics --model-id "$MODEL_ID"`.
Report missing metrics as unavailable. A completed job does not establish
recognition accuracy or deployment. Confirm `stop`, `delete` and device
writes separately. For 11101/11102 repeat Device Flow, never scrape cookies.
If concurrency remaining is zero, wait for an active job before submitting.
