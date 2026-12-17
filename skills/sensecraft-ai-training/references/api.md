# SenseCraft AI training API

Console reference: `website-sensecraft-console` at `6a414c4`, `src/config/envApi.js`,
`src/views/train/components/trainModel.vue` and `src/views/train/detection.vue`.

## Hosts (prod)

| Service | Base |
|---|---|
| Auth | `https://sensecraft-auth.seeed.cc/authapi/` |
| Train | `https://sensecraft-train-api.seeed.cc/` |
| Console AI BFF | `https://sensecraft.seeed.cc/aiserverapi` (model library: `save`, `deploy`) |
| Web media | `https://commons.wikimedia.org/w/api.php?action=query&generator=search` (`collect-web`) |
| Device firmware | `https://sensecap.seeed.cc/directapi/hardware/get_new_version?sku=` (serial `deploy` and `flash-firmware` plans) |

Test train host: `https://test-sensecraft-train-api.seeed.cc/`.

## Auth

**Do not ask the user for email/password in chat.** Use the same OAuth Device Flow as sensecraft-cli (`client_id=sensecraft-cli`):

1. `POST /api/v1/auth/oauth/device` JSON `{ "client_id": "sensecraft-cli" }` → `device_code`, `user_code`, `verification_uri_complete`
2. User opens `verification_url` in a browser and approves
3. Poll `POST /api/v1/auth/oauth/device/token` JSON  
   `{ "grant_type": "urn:ietf:params:oauth:grant-type:device_code", "device_code": "...", "client_id": "sensecraft-cli" }`  
   until `access_token` (pending → `authorization_pending`)
4. `GET /api/v1/user/getUserOrgInfo` with `Authorization: <access_token>` → `user_id`
5. Refresh later: `GET /api/v1/auth/refreshToken?refreshToken=...&appid=131`

Train calls: header `Authorization: <access_token>` (no `Bearer`), plus `user_id` / `appid=131`.

CLI Access Key (`sensecraft-cli auth info`) authorizes `{ai-host}/openapi` only — **not** `sensecraft-train-api`.

Credentials file (default): `~/.config/sensecraft-ai-training/credentials.json`

## Train endpoints used by this skill

| Action | Method | Path |
|---|---|---|
| Quick detection / image detection create | POST multipart | `/v1/api/create_task` |
| reCamera classification create | POST multipart | `/v2/api/create_task` (`data_json`) |
| Poll | GET | `/v1/api/train_status` |
| History | GET | `/v1/api/get_training_records` |
| Download | GET | `/v1/api/get_model` or `/v2/api/get_model` |
| Stop | GET | `/v1/api/stop_task` |
| Delete | GET | `/v1/api/del_model` |
| Browser model upload (image or sound) | POST multipart | `/v1/api/upload_model/{name}` |
| Browser model conversion | POST multipart | `/v1/api/convert_by_json` |
| Converted file details (reCamera Pro) | GET | `/v1/api/get_model_info?user_id&model_id&device_type&framework_type` → `display_ext` |
| reCamera validation | GET | `/v1/api/get_training_epoch_metrics` |

## Model library (save and deploy)

Console `latestModel.vue` `saveFn`, `trainModelSaveUtils.js` and the
`sscma/*/deploy.vue` pages. Same `Authorization` header; GET adds `appid=131`.

| Step | Method | Path |
|---|---|---|
| Converted file | GET | train `/v1/api/get_model?user_id&model_id&device_type` |
| Storage slot | GET | `/user/acquire_file_url?file_name={model_id}_vela.tflite&file_type=2` (reCamera Pro: `{model_id}.{display_ext}`) → `upload_url`, `file_url` |
| Store file | PUT | `upload_url`, `Content-Type: application/octet-stream`, no auth; then GET `file_url` to verify |
| Cover | GET + PUT | `/user/acquire_file_url?file_name={model_id}_cover.jpg&file_type=1`, JPEG ≤800 px |
| reCamera Pro device id | GET | `/user/get_constant` → `device_type_array` entry with `uniform_type` 53 → `id` |
| Save | POST JSON | `/model/create_model` → `data` is the saved model id |
| Details | GET | `/model/view_model?model_id` |
| Deploy file | GET | `/model/apply_model?model_id` → `model_snapshot` JSON with `arguments.url` |

`create_model` body: `name` (≤64), `description` (≤300), `content` (generated
HTML details), `preparation: []`, `adapteds` (Watcher/Grove/A1102
`["11","12","14"]`, XIAO `["7"]`, ReSpeaker `["16"]`, reCamera `["13"]`,
reCamera Pro from `get_constant`, fallback `["53"]`), `pic_url` (cover:
first photo, or a waveform of one sound sample), `task` (2 classification,
1 detection, 6 audio), `labels: [{object_id, object_name}]` in index order,
`file_url`, `version: "1.0.0"`, `checksum` (MD5 hex), `be_public: 0`,
`precision` (`"3"` FLOAT32 for reCamera Pro sound, otherwise `"1"` INT8),
`scenario: "1"`, `model_format` (2 TFLite, 5 reCamera, reCamera Pro 6 RKNN,
7 ALPKG or 8 TFJS ZIP by `display_ext`).

### Serial deploy

Console `src/device/watcher.js`, `grove.js`, `a1102.js`, `xiao32SscmaApp.js`
and `sscma/{watcher,grove,xiao,respeaker}/deploy.vue`. The plan reads `AT+VER?`
and `AT+INFO?`. If INFO already has the same `model_id` and `version`, nothing
is written.

| Device | Model region | Firmware update (when `VER?` software ≠ manifest `fwv`) |
|---|---|---|
| Watcher `37` | Xmodem, `0xA00000`, then `AT+MODEL=4` | only without SenseCraft firmware: sku `sscma_watcher_grove`, Xmodem at 0 (Console passes no firmware info) |
| Grove Vision AI V2 `36` | Xmodem, `0x400000` | sku `sscma_grove_vision_ai_v2`, Xmodem at 0 |
| A1102 `41` | `AT+MODEL=1`, then Xmodem `0x400000` | only without SenseCraft firmware: sku `A1102_himax`, Xmodem at 0 |
| XIAO ESP32S3 Sense `32` | esptool, vision `0x400000`, sound `0x500000` | sku `sscma_xiao_ai_s3` (vision) or `xiao_audio` (sound), also when the running firmware type differs |
| ReSpeaker `52` | esptool, `0x500000` | sku `sscma_respeaker` |

Himax bootloader: 921600 baud; RTS pulse, then send `1` until `Xmodem download
and burn FW image`; send `1`; Xmodem-CRC 128-byte blocks. A non-zero region
first sends the 128-byte offset block (`C0 5A`, little-endian offset, four
zero bytes, `5A C0`, rest `FF`) and answers `n` to the end prompt; the image
then answers `y`. esptool 4.8.1: `AT+BREAK` first, `write_flash -z` with
flash mode/frequency/size `keep`, no erase; firmware goes to `0x10000` when its
URL names an application image, otherwise 0. After flashing, `AT+INFO="<base64
JSON>"` (`model_id`, `version`, `arguments`, `model_name`, `model_format`,
`task`, `author`, `classes`, `checksum`) is retried up to five times.

SenseCraft firmware is detected by `AT+VER?` (two tries, 3 s each). No reply
means the device runs other firmware: collection reports `firmware_required`
and the deploy plan adds the device's firmware (reason `not SenseCraft
firmware`). Sound firmware reads model INFO with `AT+INFO`, not `AT+INFO?`.
`flash-firmware` writes only the firmware (sku per table, `workspaceFirmwareFetch.js`
WORKSPACE_DEVICE_SKU_MAP), also offering Watcher and A1102 updates when the
version differs, then confirms `AT+VER?`.

### Device test page

`deploy` (serial) and `device-preview` serve a local page fed by one serial
session (Console `src/views/sscma/index.js` and `components/audioPreview.vue`):

| Firmware | Start | Result frames |
|---|---|---|
| Vision | `AT+BREAK`, `AT+INVOKE=-1,0,0` | `INVOKE` type 1: `image` (base64 JPEG), `boxes` `[cx, cy, w, h, score, target]` in image pixels, `classes` `[score, target]` |
| Sound | `AT+START=sample`, `AT+START=invoke` | `ClassifyResult` type 2/3: `data` `[[index, score], ...]`, `allBelowThreshold`; `PCMData` for the level |

Label names come from the saved model, or from the device INFO `classes`.
`AT+BREAK` stops the stream when the page time ends.

### Synthetic and web dataset sources

`collect-synth` draws images with Pillow (random solid, gradient, noise or
block backgrounds; shape or rendered-text subjects on `--kind`) and writes
exact sidecar boxes for detection, or synthesizes 44.1 kHz one-second sounds
(pitched, swept, knocked or buzzing over room noise; the Background Noise
group gets noise only). `--seed` makes the output reproducible. Use it to
supplement real captures only.

`collect-web` searches Wikimedia Commons and stops at `--count` downloads
or 10 result pages. Images (`filetype:bitmap`, 800 px thumbnails) are
EXIF-normalized, converted to JPEG and deduplicated by image digest against
the whole dataset. Sounds (`filetype:audio`) are read directly when WAV, or
transcoded with ffmpeg when available, then cut into one-second 44.1 kHz
segments, peak-limited if needed, and deduplicated per segment. Rights
stay with the authors.

### Detection annotation sidecars

Each labeled photo keeps its boxes in `.<name>.boxes.json` next to it:
`{"digest": ..., "rects": [{"x", "y", "width", "height"}]}` in pixels, where
`digest` is the `training_data.inspect_image` SHA-256 of size + RGB bytes, so
replacing the image invalidates its boxes. The collection page loads these
rects into its editor; saving writes the same sidecar.

`collect-annotate` is the agent-side writer: `--check-only` lists each photo
with size and current box count, and `--boxes FILE` accepts
`[{"image": "name.jpg", "rects": [{"x", "y", "width", "height"}]}]` with
fractions of the image size (0-1), converts them to pixels, validates with
the same checks as the page, and writes the sidecars. Rerunning replaces an
image's boxes; the output lists images still missing boxes.

### reCamera and reCamera Pro deploy

- reCamera `40` (`CreateApplicationDialog.gotoWorkspace`): open
  `http://{ip}/#/workspace?token=&refresh_token=&action=train|model&model_id=&model_name=`
  (`train` for a training job, `model` for a saved model). The URL carries the
  session token.
- reCamera Pro `53`, image (`rc2ModelDeploy.js`, channel `rc2-model-deploy`
  v3): open `{origin}/ai-inference#deploySession=&sourceOrigin=`; wait for
  `ready` with capability `auto-enable-inference`; send `deploy-request` with
  the RKNN `File` and `manifest.modelConfig` `{algorithm: "classify", classes,
  task: 2, ai_framework: "", attr: {conf: 0, iou: 0}}` every 2 s until
  `status`; success needs `result` `status: "success"`, `inferenceEnabled` and
  `inferenceModel` equal to the file name. Trusted origins: the device origin
  and its https upgrade.
- reCamera Pro `53`, sound (`vendor/alpkg/device.js`, `ns: "alpkg-importer"`
  v1): open `{origin}/extension/alpkg/import?to={origin}/extension/acousticslab/workspaces#o=&s=`;
  after `ready`, send `begin {name, size}`, 4 MiB `chunk {seq, buffer}` and
  `end`; finish on `done` or `error`. Model format 8 (TFJS ZIP) is converted to
  `.alpkg` first (one head from the `NewHeadDense` layer); format 7 only gets
  its workspace name replaced.

## framework_type

| Id | Meaning |
|---|---|
| 1 | Image classification (browser TFJS → convert) |
| 3 | Object detection quick (prompt only) |
| 5 | Object detection with images |
| 6 | Auto-label |
| 7 | Audio |
| 11 | reCamera cloud classification |

## device_type

| Id | Device |
|---|---|
| 32 | XIAO ESP32S3 Sense |
| 36 | Grove Vision AI V2 |
| 37 | SenseCAP Watcher |
| 40 | reCamera |
| 41 | SenseCAP A1102 |
| 52 | ReSpeaker |
| 53 | reCamera Pro |

## data_json shape (classification)

```json
{
  "userId": "<user_id>",
  "classes": ["a", "b"],
  "images": {
    "a": ["data:image/jpeg;base64,...", "..."],
    "b": ["...", "..."]
  },
  "mainfest": {
    "type": "image",
    "appdata": {
      "publishResults": {},
      "trainEpochs": 50,
      "trainBatchSize": 16,
      "trainLearningRate": 0.001
    }
  }
}
```

Class order in `classes` is the label index order. The local collection
manifest preserves the shot list order. Do not sort names after packing.

- Browser image classification (`32`, `36`, `37`, `41`, `53`,
  `framework_type=1`): the local page trains with TFJS and
  Teachable Machine, then opens `/preview.html` for live scores. `upload_model`
  may return only `{"message":"Files successfully uploaded and saved."}` with
  HTTP 2xx and **no `code` field** — treat that as success. After explicit
  upload approval, send `model.json` and `model.weights.bin` to
  `upload_model/sensecraft-model-{user_id}-{hex32}`, then `file`
  (`sensecraft-tf-{user_id}-{hex32}.json` with `metadata` and labeled images
  including data URL prefixes) to `convert_by_json` with the exact same
  `{user_id}-{hex32}` (**no hyphens inside the random suffix**, matching
  Console's `uuid(32)`, because the backend splits on `-` to parse `user_id`
  and `model_id`). Poll `train_status` for that model id. If the service
  rejects the id on framework 1, poll with `framework_type=1` only and ignore
  any other `modelId`. Browser validation is not device evaluation.
- reCamera (`40`, `framework_type=11`): cloud training requires ≥20 images
  per class. Use `data_json` with data URL prefixes. Read `series.val_acc`
  and `series.val_loss` from the epoch metrics endpoint when available.

## Sound classification (framework_type=7)

Console `audioClassification.vue`, `audioUtils.js` and `audioModelExport.js`.
Devices: XIAO ESP32S3 Sense `32`, ReSpeaker `52`, reCamera Pro `53`.

- Samples: 44.1 kHz mono, 44032 samples (one second) each. Spectrogram 43 ×
  232 (frame 2048, hop 1024, Blackman window, `0.5·ln(power + 1.192e-7)`,
  z-score). Background Noise comes first and needs ≥20 samples; other groups
  8-30; at most 6 groups. Internal labels are `_background_noise_`, `class0`,
  `class1`, ….
- Training: speech-commands 0.5.4 `BROWSER_FFT` transfer learning on
  TensorFlow.js 1.3.1, 50 epochs, validation split 0.15.
- Upload: `upload_model/sensecraft-model-{user_id}-{hex32}` with `model.json`
  and `model.weights.bin`; reCamera Pro adds `metadata.json` (`wordLabels`
  with `_background_noise_` then the sound names), rewrites `model.json` as
  `layers-model` with path `model.weights.bin`, and uses
  `Authorization: Bearer <token>`.
- Convert: `convert_by_json` multipart `file`
  (`sensecraft-audio-tf-{user_id}-{hex32}.json`: `userId`, `audios`
  keyed by internal label with `frequencyFrames`, `audioData`,
  `blobFilePath: sample-{i}.wav` per group, `metadata.words`, `classes` as
  display names, `manifest.modelType: speechCommands`) and `rawData_zip`
  (`audio-samples-{user_id}-{hex32}.zip`, flat `sample-1.wav` … numbered
  across all groups), plus `framework_type=7` and `device_type`.

## detection images JSON (framework_type=5)

Console `detection.vue` `sendJsonFile` shape. Multipart field name is `file`.

```json
{
  "class": "cup",
  "user_id": "<user_id>",
  "pictures": [
    {
      "id": "img...",
      "img": "<raw base64, no data: prefix>",
      "rects": [{ "x": 0, "y": 0, "width": 640, "height": 480 }]
    }
  ]
}
```

- Need ≥10 pictures with non-empty `rects` (Console gate).
- `rects` are original-image pixel coordinates. `detect-images --dir` requires
  saved boxes matching each image digest. Missing, stale or invalid boxes
  block submission. No full-frame boxes are synthesized.
- Also send form fields: `prompt`, `user_id`, `framework_type=5`, `device_type`.

## Status polling

`train_status.data.status` is either a percent string (`"20"`) or terminal `done` / `error`.
