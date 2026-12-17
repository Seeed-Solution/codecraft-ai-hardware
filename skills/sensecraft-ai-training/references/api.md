# SenseCraft AI training API

Console reference: `website-sensecraft-console` at `6a414c4`, `src/config/envApi.js`,
`src/views/train/components/trainModel.vue` and `src/views/train/detection.vue`.

## Hosts (prod)

| Service | Base |
|---|---|
| Auth | `https://sensecraft-auth.seeed.cc/authapi/` |
| Train | `https://sensecraft-train-api.seeed.cc/` |
| Console AI BFF | `https://sensecraft.seeed.cc/aiserverapi` (model library: `save`, `deploy-watcher`) |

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
| Watcher browser model upload | POST multipart | `/v1/api/upload_model/{name}` |
| Watcher conversion | POST multipart | `/v1/api/convert_by_json` |
| reCamera validation | GET | `/v1/api/get_training_epoch_metrics` |

## Model library (save and deploy)

Console `latestModel.vue` `saveFn`, `trainModelSaveUtils.js` and
`sscma/watcher/deploy.vue`. Same `Authorization` header; GET adds `appid=131`.

| Step | Method | Path |
|---|---|---|
| Converted file | GET | train `/v1/api/get_model?user_id&model_id&device_type` |
| Storage slot | GET | `/user/acquire_file_url?file_name={model_id}_vela.tflite&file_type=2` → `upload_url`, `file_url` |
| Store file | PUT | `upload_url`, `Content-Type: application/octet-stream`, no auth; then GET `file_url` to verify |
| Save | POST JSON | `/model/create_model` → `data` is the saved model id |
| Details | GET | `/model/view_model?model_id` |
| Deploy file | GET | `/model/apply_model?model_id` → `model_snapshot` JSON with `arguments.url` |

`create_model` body: `name` (≤64), `description` (≤300), `content: ""`,
`preparation: []`, `adapteds` (Watcher/Grove/A1102 `["11","12","14"]`, XIAO
`["7"]`, reCamera `["13"]`), `pic_url: ""`, `task` (2 classification, 1
detection, 6 audio), `labels: [{object_id, object_name}]` in index order,
`file_url`, `version: "1.0.0"`, `checksum` (MD5 hex), `be_public: 0`,
`precision: "1"` (INT8), `scenario: "1"`, `model_format` (2 TFLite, 5 reCamera).

Watcher flashing (`src/device/watcher.js`): 921600 baud; RTS low/high then
send `1` until `Xmodem download and burn FW image`; send `1`; Xmodem-CRC
128-byte blocks. First send the 128-byte offset block (`C0 5A`, little-endian
`0x00A00000`, four zero bytes, `5A C0`, rest `FF`) and answer `n` to the end
prompt, then send the model and answer `y`. After RTS reset: `AT+MODEL=4`,
`AT+INFO=""`, `AT+STAT?`, `AT+INFO="<base64 JSON>"` (`model_id`, `version`,
`arguments`, `model_name`, `model_format`, `task`, `author`, `classes`,
`checksum`), up to five tries, verified with `AT+INFO?`. Console also updates
firmware when the version differs; this Skill does not.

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

- Watcher (`37`, `framework_type=1`): the local page trains with TFJS and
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
