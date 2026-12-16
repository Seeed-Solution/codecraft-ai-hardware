---
name: sensecraft-ai-training
description: >-
  Train SenseCraft AI models via Console train APIs: dataset capture/pack,
  detection quick-train, reCamera cloud classification, status/download.
  Use when the user asks to collect a training dataset, train classification
  or object detection on SenseCraft AI, or automate sensecraft.seeed.cc/ai/training.
---

# SenseCraft AI Training

Automate the SenseCraft AI Console training flow (`website-sensecraft-console` → `sensecraft-train-api`) for agents. Does **not** use gadgets-cloud DeviceKey APIs.

## Scope

| In | Out |
|---|---|
| Browser Device Flow auth (same `client_id=sensecraft-cli` as sensecraft-cli) | Asking the user for email/password in chat |
| Dataset pack + local capture page | Browser TFJS train for Grove/XIAO/Watcher (guide Console, or use reCamera cloud path) |
| Detection quick-train (`framework_type=3`) | Local USB flash (L3 Console) |
| reCamera cloud classification (`framework_type=11`) | Treating CLI Access Key as train-api auth |

Train calls need a **user-center access token** (JWT). sensecraft-cli’s saved Access Key is for `/openapi` only and does **not** authorize `sensecraft-train-api`. This skill uses the same browser Device Flow as the CLI, then keeps the login JWT for training.

## Working directory

```bash
cd <this-skill-root>
python3 scripts/train_cli.py --help
```

Credentials: `~/.config/sensecraft-ai-training/credentials.json`  
Override: `SENSECRAFT_AI_TRAINING_CONFIG`. Never print `token` / `refresh_token` / Access Key secrets.

## User flow diagram

Read [references/user-flow.md](references/user-flow.md) before running steps. It is the canonical end-to-end path (auth → collect → train → download → deploy handoff).

## Agent workflow

1. **Auth (CLI-style Device Flow — no password)**
   ```bash
   python3 scripts/train_cli.py auth status
   ```
   If missing/expired:
   ```bash
   python3 scripts/train_cli.py auth init --no-wait
   ```
   Show `verification_url` unchanged, **end the turn**. After the user authorizes in the browser:
   ```bash
   python3 scripts/train_cli.py auth init --device-code <device_code>
   python3 scripts/train_cli.py auth status
   ```
   Do **not** ask for email/password. Do **not** run bare interactive wizards that need a TTY password prompt.
2. **Ask the user**: task type (detection quick vs classification), target device, class names / object prompt, whether they already have images.
3. **Collect data**
   - User has folders: one subdirectory per class with images.
   - Need webcam: start capture page, tell user to open the URL, export ZIP, unpack.
   ```bash
   python3 scripts/train_cli.py collect-serve --port 8765
   ```
4. **Pack** (classification)
   ```bash
   python3 scripts/train_cli.py dataset-pack --dir "$WORKDIR/dataset" --out "$WORKDIR/data.json"
   ```
5. **Train**
   - Detection quick (no images):
     ```bash
     python3 scripts/train_cli.py detect-quick --prompt "cup" --device 36 --wait
     ```
   - reCamera classification (≥20 images/class):
     ```bash
     python3 scripts/train_cli.py classify-recamera --dir "$WORKDIR/dataset" --wait
     ```
6. **Download / cleanup**
   ```bash
   python3 scripts/train_cli.py download --model-id <id> --out "$WORKDIR/model.bin"
   python3 scripts/train_cli.py records
   ```

Sensitive writes (`delete`, `stop`): confirm with the user first.

## Device and framework cheatsheet

See [references/api.md](references/api.md).

- Quick detection default device: Grove Vision AI V2 (`36`)
- Cloud classification: reCamera only (`40`, framework `11`)
- Other classification devices use browser TFJS in Console — do not fake `convert_by_json` without a trained TFJS model

## Rules

1. Prefer this skill’s `train_cli.py` over scraping Console cookies or guessing URLs.
2. Never log secrets. `auth status` must not print tokens.
3. Do not call gadgets-cloud for training.
4. After `--wait`, report terminal `status` (`done` / `error`) and `model_id` only.
5. If auth fails with 11101/11102, re-run Device Flow (`auth init --no-wait`); do not invent tokens; do not ask for passwords.
6. Train API concurrent limit is typically 2; if create returns remaining=0, wait for an undone job before starting another.
7. sensecraft-cli Access Key auth is separate; do not claim CLI `auth info` alone is enough for train-api.
