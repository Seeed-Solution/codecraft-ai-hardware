# SenseCraft AI training API

Console source of truth: `website-sensecraft-console` `src/config/envApi.js` + `src/views/train/*`.

## Hosts (prod)

| Service | Base |
|---|---|
| Auth | `https://sensecraft-auth.seeed.cc/authapi/` |
| Train | `https://sensecraft-train-api.seeed.cc/` |
| Console AI BFF | `https://sensecraft.seeed.cc/aiserverapi` (not required for train_cli) |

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
| Browser TF convert | POST | `/v1/api/convert_by_json` (not automated here) |
| Browser TF upload | POST | `/v1/api/upload_model/{name}` (not automated here) |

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

Class order in `classes` is the label index order. Do not sort names after packing.

reCamera (`framework_type=11`) requires ≥20 images per class.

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
- `rects` are pixel coordinates on the image; `train_cli.py detect-images --dir` uses full-frame rects when no custom boxes.
- Also send form fields: `prompt`, `user_id`, `framework_type=5`, `device_type`.

## Status polling

`train_status.data.status` is either a percent string (`"20"`) or terminal `done` / `error`.
