# SenseCraft AI training — user flow

Canonical end-to-end path for agents. Follow this; do not invent auth or train steps.

```mermaid
flowchart TD
  A[用户: 帮我训练 / 识别某物体] --> B[加载 sensecraft-ai-training]
  B --> C{auth status 已登录?}

  C -->|否| D["auth init --no-wait"]
  D --> E[把 verification_url 原样给用户]
  E --> F[用户浏览器打开并点授权<br/>不收邮箱密码]
  F --> G["auth init --device-code"]
  G --> H[本机写入 credentials.json<br/>JWT + user_id]
  C -->|是| I[继续]
  H --> I

  I --> J{任务类型?}

  J -->|识别某物体 / 目标检测<br/>Watcher Grove XIAO 等| K{用户明确要求<br/>快速训练且不用采图?}
  K -->|否 默认| N{已有 ≥10 张物体图?}
  N -->|无| P["collect-serve 打开采集页"]
  P --> Q[用户采集 / Export ZIP / 解压到 images/]
  Q --> O
  N -->|有| O["detect-images --prompt --dir --device --wait<br/>framework 5"]
  O --> M

  K -->|是 且已确认| L["detect-quick --wait<br/>framework 3 无图"]
  L --> M

  J -->|图像分类 reCamera| R{已有按类别分好的图片?}
  R -->|有| S[类别子目录各 ≥20 张]
  R -->|无| P2["collect-serve"]
  P2 --> S
  S --> T["classify-recamera --wait"]
  T --> M

  J -->|多类分类<br/>Grove / XIAO / Watcher| U[本 Skill 不自动训<br/>引导 Console 浏览器 TFJS]

  M[sensecraft-train-api<br/>create_task → train_status] --> V{status}
  V -->|done| W["download --model-id"]
  V -->|error| X[回报错误 / 可 stop]
  W --> Y[records 可选]
  Y --> Z{要部署到设备?}
  Z -->|是| AA[Console 或 sensecraft-cli<br/>本地刷机 L3]
  Z -->|否| AB[结束]
```

## Agent checklist

1. Never ask for email/password; only Device Flow URL.
2. CLI Access Key ≠ train-api auth; this skill keeps the Device Flow JWT.
3. Concurrent train limit is typically 2.
4. For “识别 X” / cup / Watcher recognition: **collect → detect-images**. Do not default to detect-quick.
5. detect-quick only after explicit user consent that they want text-only quick train without images.
6. Commands: see `SKILL.md`; API details: `api.md`.
