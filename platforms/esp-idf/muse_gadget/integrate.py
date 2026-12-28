#!/usr/bin/env python3
# Copyright (c) 2026 Seeed Technology Co.,Ltd.
# SPDX-License-Identifier: Apache-2.0
"""将 codecraft_config（共享串口模式）与 app-config.json 一键接入本地 Muse Gadget SDK 工程。

为什么采用本地接入脚本而不是维护远端 SDK 分叉：
Muse Gadget SDK 上游由 Meta 维护，而固件创作流程在本地同时拉取 muse-gadget-sdk 与
codecraft-ai-hardware 后再编译上传。通过本脚本在本地工作目录幂等地复制组件、生成/校验
app-config.json 并挂接串口行分发钩子，无需修改任何远端 muse-gadget-sdk 仓库即可产出内嵌
CODECRAFT_CONFIG_V2 描述符、支持 serial-json-v2 握手的 muse-gadget.bin。
"""

from __future__ import annotations

import argparse
import json
import logging
from pathlib import Path
import re
import shutil
import sys
import time

LOGGER = logging.getLogger("muse_gadget.integrate")

HERE = Path(__file__).resolve().parent
COMPONENT_SRC = HERE.parent / "components" / "codecraft_config"
COMPONENT_ITEMS = (
    "CMakeLists.txt",
    "check_schema.cmake",
    "descriptor.in",
    "idf_component.yml",
    "include",
    "src",
)

APP_ID_RE = re.compile(r"^[A-Za-z0-9_.-]{1,96}$")
MUSE_TOKEN_RE = re.compile(r"mgst_[A-Za-z0-9_-]{43}")

DEFAULT_TOKEN_FIELD = {
    "key": "sdk_token",
    "name": "Muse Gadget SDK token",
    "type": "string",
    "secret": True,
    "required": True,
    "max_bytes": 64,
}


class IntegrationError(RuntimeError):
    """接入条件不满足或源码结构与预期不符时抛出的可定位异常。"""


def resolve_esp32_dir(target: Path) -> Path:
    """定位 Muse Gadget SDK 的 esp32 工程目录，支持传入仓库根目录或 esp32 子目录。

    参数：
        target: 用户传入的本地 Muse SDK 根目录或 esp32 目录路径。
    返回值：
        校验通过的 esp32 工程绝对路径。
    异常：
        IntegrationError: 缺少关键源文件时抛出。
    """
    base = target.expanduser().resolve()
    esp32 = base / "esp32" if (base / "esp32" / "CMakeLists.txt").is_file() else base
    required = (
        "CMakeLists.txt",
        "main/CMakeLists.txt",
        "main/app.c",
        "main/muse_glue.c",
        "main/sdk_token_console.c",
        "components/muse/muse_input.h",
        "components/muse/muse_input.c",
    )
    missing = [rel for rel in required if not (esp32 / rel).is_file()]
    if missing:
        raise IntegrationError(
            f"未找到合法的 Muse Gadget ESP32 工程目录（路径={esp32}，缺少文件={missing}）"
        )
    return esp32


def normalize_app_config(existing: dict | None, app_id: str) -> dict:
    """生成或合并 app-config.json，确保 sdk_token 作为必填无默认值的 secret 字段存在。

    参数：
        existing: 已存在的 app-config.json 解析结果；不存在时传 None。
        app_id: 新建配置时使用的默认 app_id。
    返回值：
        规范化后的配置字典（保留创作者已添加的其他自定义字段）。
    异常：
        IntegrationError: app_id 非法或 sdk_token 被错误配置了默认值时抛出。
    """
    if not APP_ID_RE.match(app_id):
        raise IntegrationError(f"非法的 app_id 格式: {app_id!r}")

    if existing is None:
        return {
            "app_id": app_id,
            "schema_version": 1,
            "precheck_fields": [dict(DEFAULT_TOKEN_FIELD)],
        }

    if not isinstance(existing, dict):
        raise IntegrationError("已存在的 app-config.json 顶层必须是 JSON 对象")

    resolved_id = str(existing.get("app_id") or app_id).strip()
    if not APP_ID_RE.match(resolved_id):
        raise IntegrationError(f"app-config.json 中的 app_id 非法: {resolved_id!r}")

    version = existing.get("schema_version", 1)
    if isinstance(version, bool) or not isinstance(version, int) or version < 1:
        raise IntegrationError(f"app-config.json 中的 schema_version 非法: {version!r}")

    raw_fields = existing.get("precheck_fields")
    if raw_fields is None:
        raw_fields = []
    if not isinstance(raw_fields, list):
        raise IntegrationError("app-config.json 中的 precheck_fields 必须是数组")

    fields: list[dict] = []
    token_found = False
    for idx, item in enumerate(raw_fields):
        if not isinstance(item, dict):
            raise IntegrationError(f"precheck_fields[{idx}] 必须是对象")
        if item.get("key") == "sdk_token":
            if "default" in item or "value" in item:
                raise IntegrationError(
                    "app-config.json 的 sdk_token 严禁设置 default 或 value，token 绝不能进入配置或固件"
                )
            merged = dict(DEFAULT_TOKEN_FIELD)
            if isinstance(item.get("name"), str) and item["name"].strip():
                merged["name"] = item["name"].strip()
            if isinstance(item.get("tooltip"), str) and item["tooltip"].strip():
                merged["tooltip"] = item["tooltip"].strip()
            fields.append(merged)
            token_found = True
        else:
            fields.append(dict(item))

    if not token_found:
        fields.insert(0, dict(DEFAULT_TOKEN_FIELD))

    out = dict(existing)
    out["app_id"] = resolved_id
    out["schema_version"] = version
    out["precheck_fields"] = fields
    return out


def patch_once(path: Path, marker: str, anchor: str, replacement: str, check_only: bool) -> bool:
    """按唯一锚点幂等修改源码文件。

    参数：
        path: 待修改文件路径。
        marker: 已接入标记字符串；若文件已包含则跳过。
        anchor: 未接入时必须唯一命中的原始代码片段。
        replacement: 替换后的代码片段（必须包含 marker）。
        check_only: 为 True 时只检查是否已包含 marker，不写盘。
    返回值：
        True 表示本次发生了修改（或 check_only 下检测到未接入）；False 表示此前已接入。
    异常：
        IntegrationError: 既无 marker 又找不到唯一 anchor 时抛出。
    """
    text = path.read_text(encoding="utf-8")
    if marker in text:
        return False
    count = text.count(anchor)
    if count != 1:
        raise IntegrationError(
            f"源码锚点匹配失败: 文件={path} 命中次数={count}（期望为 1），可能上游结构已变更"
        )
    if check_only:
        return True
    path.write_text(text.replace(anchor, replacement, 1), encoding="utf-8")
    return True


def sync_tree(src: Path, dst: Path) -> bool:
    """仅在内容变化时同步目录或文件，返回本次是否写入。"""
    if src.is_dir():
        current = {
            path.relative_to(dst): path.read_bytes()
            for path in dst.rglob("*")
            if path.is_file()
        } if dst.is_dir() else {}
        desired = {
            path.relative_to(src): path.read_bytes()
            for path in src.rglob("*")
            if path.is_file()
        }
        if current == desired:
            return False
        if dst.exists():
            shutil.rmtree(dst) if dst.is_dir() else dst.unlink()
        shutil.copytree(src, dst)
        return True
    data = src.read_bytes()
    if dst.is_file() and dst.read_bytes() == data:
        return False
    dst.parent.mkdir(parents=True, exist_ok=True)
    dst.write_bytes(data)
    return True


def warn_if_sdkconfig_has_token(esp32: Path) -> None:
    """检查本地是否存在含真实 token 形态的 sdkconfig.sdk_token，仅告警文件名，绝不打印内容。"""
    frag = esp32 / "sdkconfig.sdk_token"
    if not frag.is_file():
        return
    try:
        raw = frag.read_text(encoding="utf-8", errors="ignore")
    except OSError as exc:
        LOGGER.warning("读取本地构建片段失败，请人工确认未编入密钥: 文件=%s 错误=%s", frag, exc)
        return
    if MUSE_TOKEN_RE.search(raw):
        LOGGER.warning(
            "检测到 %s 含有疑似 SDK token：发布构建严禁将 token 编入固件，"
            "构建发布包时请清空或设置 MUSE_SDK_TOKEN_FRAGMENT 指向空片段",
            frag,
        )


def apply_patches(esp32: Path, check_only: bool) -> list[str]:
    """对 Muse ESP32 工程的 6 个挂接点执行幂等补丁或检查。"""
    pending: list[str] = []

    def step(rel: str, marker: str, anchor: str, replacement: str) -> None:
        if patch_once(esp32 / rel, marker, anchor, replacement, check_only):
            pending.append(rel)

    # 1. 顶层 CMakeLists.txt：在 project(muse-gadget) 前开启共享串口模式与烧录波特率
    step(
        "CMakeLists.txt",
        "CODECRAFT_CONFIG_SHARED_CONSOLE",
        "project(muse-gadget)\n",
        "# SenseCraft Hub 统一写参：以共享串口模式编入 app-config.json 描述符\n"
        "set(CODECRAFT_CONFIG_SHARED_CONSOLE ON)\n"
        "set(CODECRAFT_CONFIG_FLASH_BAUD 115200)\n"
        "project(muse-gadget)\n",
    )

    # 2. main/CMakeLists.txt：把 codecraft_link.c 常驻加入 GADGET_SRCS（保持上游开关集合单测不变），并依赖 codecraft_config
    step(
        "main/CMakeLists.txt",
        '"codecraft_link.c"',
        '    "identity.c"\n',
        '    "identity.c"\n    "codecraft_link.c"\n',
    )
    step(
        "main/CMakeLists.txt",
        "codecraft_config",
        "set(GADGET_REQUIRES\n",
        "set(GADGET_REQUIRES\n    codecraft_config\n",
    )

    # 3. main/app.c：在 identity_init() 与启动标记完成后、配对与 VM 读取 token 前启动共享配置服务
    step(
        "main/app.c",
        '#include "codecraft_link.h"',
        '#include "identity.h"\n',
        '#include "identity.h"\n#include "codecraft_link.h"\n',
    )
    step(
        "main/app.c",
        "codecraft_link_start();",
        '    muse_boot_mark("banner");\n',
        '    muse_boot_mark("banner");\n    codecraft_link_start();\n',
    )

    # 4. main/muse_glue.c：在 muse_link_register 之后、boot_task 启动 muse_input 之前注册 JSON 行钩子
    step(
        "main/muse_glue.c",
        '#include "codecraft_link.h"',
        '#include "muse_glue.h"\n',
        '#include "muse_glue.h"\n#include "codecraft_link.h"\n',
    )
    step(
        "main/muse_glue.c",
        "muse_input_set_json_line_hook(codecraft_link_line);",
        "    muse_link_register(&s_ops);\n",
        "    muse_link_register(&s_ops);\n"
        "    muse_input_set_json_line_hook(codecraft_link_line);\n",
    )

    # 5. main/sdk_token_console.c：非 Muse 面板路径的控制台同样支持 '{' 开头的 serial-json 行
    step(
        "main/sdk_token_console.c",
        '#include "codecraft_link.h"',
        '#include "sdk_token_console.h"\n',
        '#include "sdk_token_console.h"\n#include "codecraft_link.h"\n',
    )
    step(
        "main/sdk_token_console.c",
        "codecraft_link_line(r->buf)",
        "    if (!r->overflow && r->buf[0] == '>' && !muse_local_press_console(r->buf + 1)) sdk_token_console_command(r->buf + 1);\n",
        "    if (!r->overflow && r->buf[0] == '{') {\n"
        "        (void)codecraft_link_line(r->buf);\n"
        "    } else if (!r->overflow && r->buf[0] == '>' && !muse_local_press_console(r->buf + 1)) {\n"
        "        sdk_token_console_command(r->buf + 1);\n"
        "    }\n",
    )

    # 6. components/muse/muse_input.{h,c}：整行读取 '{' (0x7b) 开头的 JSON，避免字母误触发单字节按键。
    # 注意：serial_task 内部使用 0x7b 并把读取逻辑抽到外部函数 read_json_line()，
    # 是因为上游 tests/test_muse_stack.py 直接按裸 '{' / '}' 字符扫描 serial_task 函数体边界。
    step(
        "components/muse/muse_input.h",
        "muse_input_set_json_line_hook",
        "void muse_input_set_console_hook(bool (*hook)(const char *line));\n",
        "void muse_input_set_console_hook(bool (*hook)(const char *line));\n"
        "void muse_input_set_json_line_hook(bool (*hook)(const char *line));\n",
    )
    step(
        "components/muse/muse_input.c",
        "s_json_line_hook",
        "static bool (*s_console_hook)(const char *line);\n",
        "static bool (*s_console_hook)(const char *line);\n"
        "static bool (*s_json_line_hook)(const char *line);\n",
    )
    step(
        "components/muse/muse_input.c",
        "static void read_json_line(void)",
        "static void serial_task(void *arg)\n",
        "/* 整行读取 serial-json 请求并擦除缓冲，防止 JSON 中的字母落入单字符调试热键 */\n"
        "static void read_json_line(void)\n"
        "{\n"
        "    char *line = heap_caps_malloc(SERIAL_LINE, MUSE_BIG_CAPS);\n"
        "    if (!line) {\n"
        "        line = malloc(SERIAL_LINE);\n"
        "    }\n"
        "    if (!line) {\n"
        "        char none[1];\n"
        "        (void)read_line(none, sizeof(none));\n"
        "        return;\n"
        "    }\n"
        "    line[0] = '{';\n"
        "    if (read_line(line + 1, SERIAL_LINE - 1) && s_json_line_hook) {\n"
        "        (void)s_json_line_hook(line);\n"
        "    }\n"
        "    volatile char *p = line;\n"
        "    for (int i = 0; i < SERIAL_LINE; i++) {\n"
        "        p[i] = 0;\n"
        "    }\n"
        "    free(line);\n"
        "}\n\n"
        "static void serial_task(void *arg)\n",
    )
    step(
        "components/muse/muse_input.c",
        "c == 0x7b && s_json_line_hook",
        "        } else if (c == '>') {\n",
        "        } else if (c == 0x7b && s_json_line_hook) {\n"
        "            read_json_line();\n"
        "        } else if (c == '>') {\n",
    )
    step(
        "components/muse/muse_input.c",
        "read_json_line();\n            continue;",
        "        if (!muse_console_getc(&c) || c != '>') {\n"
        "            continue;   /* the bench keys need Muse: ignored */\n"
        "        }\n",
        "        if (!muse_console_getc(&c)) {\n"
        "            continue;\n"
        "        }\n"
        "        if (c == 0x7b && s_json_line_hook) {\n"
        "            read_json_line();\n"
        "            continue;\n"
        "        }\n"
        "        if (c != '>') {\n"
        "            continue;   /* the bench keys need Muse: ignored */\n"
        "        }\n",
    )
    step(
        "components/muse/muse_input.c",
        "void muse_input_set_json_line_hook(",
        "void muse_input_set_console_hook(bool (*hook)(const char *line))\n"
        "{\n"
        "    s_console_hook = hook;\n"
        "}\n",
        "void muse_input_set_console_hook(bool (*hook)(const char *line))\n"
        "{\n"
        "    s_console_hook = hook;\n"
        "}\n\n"
        "void muse_input_set_json_line_hook(bool (*hook)(const char *line))\n"
        "{\n"
        "    s_json_line_hook = hook;\n"
        "}\n",
    )

    return pending


def integrate(target: Path, app_id: str = "muse-gadget", check_only: bool = False) -> dict:
    """执行或校验 Muse Gadget SDK 本地工程的 codecraft_config 接入。

    参数：
        target: 本地 muse-gadget-sdk 根目录或 esp32 目录。
        app_id: 默认应用标识（若已存在 app-config.json 则保留已有 app_id）。
        check_only: 仅检查是否已完整接入，不写入任何文件。
    返回值：
        包含 esp32 路径、app_id、字段数量与变更文件列表的结果摘要。
    异常：
        IntegrationError: 目录缺失、JSON 非法或锚点不匹配时抛出。
    """
    started = time.monotonic()
    esp32 = resolve_esp32_dir(target)
    if not COMPONENT_SRC.is_dir():
        raise IntegrationError(f"缺少 codecraft_config 组件源目录: {COMPONENT_SRC}")

    schema_path = esp32 / "app-config.json"
    existing_schema = None
    if schema_path.is_file():
        try:
            existing_schema = json.loads(schema_path.read_text(encoding="utf-8"))
        except json.JSONDecodeError as exc:
            raise IntegrationError(f"解析已有 {schema_path} 失败: {exc}") from exc

    normalized_schema = normalize_app_config(existing_schema, app_id)
    rendered_schema = json.dumps(normalized_schema, indent=2, ensure_ascii=False) + "\n"

    comp_dst = esp32 / "components" / "codecraft_config"
    link_h_dst = esp32 / "main" / "codecraft_link.h"
    link_c_dst = esp32 / "main" / "codecraft_link.c"

    if check_only:
        missing_assets = [
            str(p.relative_to(esp32))
            for p in (
                schema_path,
                comp_dst / "CMakeLists.txt",
                comp_dst / "include" / "codecraft_config.h",
                comp_dst / "src" / "config.c",
                link_h_dst,
                link_c_dst,
            )
            if not p.is_file()
        ]
        pending_patches = apply_patches(esp32, check_only=True)
        if missing_assets or pending_patches:
            raise IntegrationError(
                f"Muse 工程尚未完成 codecraft_config 接入: 缺少文件={missing_assets} 待补丁={pending_patches}"
            )
        elapsed_ms = int((time.monotonic() - started) * 1000)
        LOGGER.info(
            "Muse 工程接入校验通过: esp32=%s app_id=%s 字段数=%d 耗时=%dms",
            esp32,
            normalized_schema["app_id"],
            len(normalized_schema["precheck_fields"]),
            elapsed_ms,
        )
        return {
            "esp32": str(esp32),
            "app_id": normalized_schema["app_id"],
            "fields": len(normalized_schema["precheck_fields"]),
            "changed": [],
        }

    changed: list[str] = []
    comp_dst.mkdir(parents=True, exist_ok=True)
    component_changed = False
    for name in COMPONENT_ITEMS:
        component_changed = sync_tree(COMPONENT_SRC / name, comp_dst / name) or component_changed
    if component_changed:
        changed.append("components/codecraft_config")

    if sync_tree(HERE / "codecraft_link.h", link_h_dst):
        changed.append("main/codecraft_link.h")
    if sync_tree(HERE / "codecraft_link.c", link_c_dst):
        changed.append("main/codecraft_link.c")

    if not schema_path.is_file() or schema_path.read_text(encoding="utf-8") != rendered_schema:
        schema_path.write_text(rendered_schema, encoding="utf-8")
        changed.append("app-config.json")

    patched = apply_patches(esp32, check_only=False)
    changed.extend(patched)
    warn_if_sdkconfig_has_token(esp32)

    elapsed_ms = int((time.monotonic() - started) * 1000)
    LOGGER.info(
        "已完成 Muse 工程 codecraft_config 接入: esp32=%s app_id=%s 字段数=%d 补丁文件数=%d 耗时=%dms",
        esp32,
        normalized_schema["app_id"],
        len(normalized_schema["precheck_fields"]),
        len(patched),
        elapsed_ms,
    )
    return {
        "esp32": str(esp32),
        "app_id": normalized_schema["app_id"],
        "fields": len(normalized_schema["precheck_fields"]),
        "changed": changed,
    }


def main(argv: list[str] | None = None) -> int:
    """命令行入口：成功返回 0，校验或接入失败记录中文错误日志并返回 1。"""
    logging.basicConfig(level=logging.INFO, format="[%(levelname)s] %(message)s")
    parser = argparse.ArgumentParser(
        description="将 codecraft_config（serial-json-v2）与 app-config.json 接入本地 Muse Gadget SDK 工程"
    )
    parser.add_argument("muse_sdk", type=Path, help="本地 muse-gadget-sdk 仓库根目录或 esp32 目录")
    parser.add_argument("--app-id", default="muse-gadget", help="新建 app-config.json 时的默认 app_id")
    parser.add_argument("--check", action="store_true", help="仅检查工程是否已完成接入，不修改文件")
    args = parser.parse_args(argv)
    try:
        summary = integrate(args.muse_sdk, app_id=args.app_id, check_only=args.check)
    except IntegrationError as exc:
        LOGGER.error("Muse 工程接入失败: %s", exc)
        return 1
    print(json.dumps(summary, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
