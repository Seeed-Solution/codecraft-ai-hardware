# SenseCraft AI training — user flow

Canonical end-to-end path for agents. Follow this; do not invent auth or train steps.

```mermaid
flowchart TD
  A[用户: 帮我训练模型] --> B[加载 sensecraft-ai-training]
  B --> C{auth status 已登录?}

  C -->|否| D["auth init --no-wait"]
  D --> E[把 verification_url 原样给用户]
  E --> F[用户浏览器打开并点授权<br/>不收邮箱密码]
  F --> G["auth init --device-code"]
  G --> H[本机写入 credentials.json<br/>JWT + user_id]
  C -->|是| I[继续]
  H --> I

  I --> J{任务类型?}

  J -->|目标检测 快速| K[用户给物体名 prompt<br/>选设备 默认 36 Grove]
  K --> L["detect-quick --wait"]
  L --> M[sensecraft-train-api<br/>create_task → train_status]

  J -->|图像分类 reCamera| N{已有按类别分好的图片?}
  N -->|有| O[类别子目录各 ≥20 张]
  N -->|无| P["collect-serve 打开采集页"]
  P --> Q[用户摄像头采集 / Export ZIP / 解压]
  Q --> O
  O --> R["dataset-pack 或直接 --dir"]
  R --> S["classify-recamera --wait"]
  S --> M

  J -->|其它板子分类<br/>Grove / XIAO / Watcher| T[本 Skill 不自动训<br/>引导 Console 浏览器 TFJS]

  M --> U{status}
  U -->|done| V["download --model-id"]
  U -->|error| W[回报错误 / 可 stop]
  V --> X[records 可选]
  X --> Y{要部署到设备?}
  Y -->|是| Z[Console 或 sensecraft-cli<br/>本地刷机 L3]
  Y -->|否| AA[结束]
```

## Agent checklist

1. Never ask for email/password; only Device Flow URL.
2. CLI Access Key ≠ train-api auth; this skill keeps the Device Flow JWT.
3. Concurrent train limit is typically 2.
4. Commands: see `SKILL.md`; API details: `api.md`.
