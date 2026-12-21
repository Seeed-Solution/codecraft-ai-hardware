# Copyright (c) 2026 Seeed Technology Co.,Ltd.
# SPDX-License-Identifier: Apache-2.0
"""在最小 Muse 工程夹具上验证一键接入脚本：幂等、检查模式、保留已有字段、拒绝 token 默认值。"""

from __future__ import annotations

import importlib.util
import json
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[4]
SCRIPT = ROOT / "platforms/esp-idf/muse_gadget/integrate.py"

spec = importlib.util.spec_from_file_location("muse_gadget_integrate", SCRIPT)
integrate = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(integrate)


def write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def fake_muse(tmp_path: Path) -> Path:
    """只放入脚本依赖的锚点，避免把整份上游 SDK 拷进测试。"""
    esp32 = tmp_path / "muse-gadget-sdk" / "esp32"
    write(esp32 / "CMakeLists.txt", 'include("project.cmake")\nproject(muse-gadget)\n')
    write(esp32 / "main/CMakeLists.txt", 'set(GADGET_SRCS\n    "identity.c"\n)\nset(GADGET_REQUIRES\n    nvs_flash\n)\n')
    write(esp32 / "main/app.c", '#include "identity.h"\nvoid app_run(void) {\n    muse_boot_mark("banner");\n}\n')
    write(esp32 / "main/muse_glue.c", '#include "muse_glue.h"\nvoid muse_glue_start(void) {\n    muse_link_register(&s_ops);\n}\n')
    write(
        esp32 / "main/sdk_token_console.c",
        '#include "sdk_token_console.h"\n'
        "static void feed(void) {\n"
        "    if (!r->overflow && r->buf[0] == '>' && !muse_local_press_console(r->buf + 1)) sdk_token_console_command(r->buf + 1);\n"
        "}\n",
    )
    write(
        esp32 / "components/muse/muse_input.h",
        "void muse_input_set_console_hook(bool (*hook)(const char *line));\n",
    )
    write(
        esp32 / "components/muse/muse_input.c",
        "static bool (*s_console_hook)(const char *line);\n"
        "static void serial_task(void *arg)\n{\n"
        "        } else if (c == '>') {\n"
        "}\n"
        "static void safe_serial_task(void *arg)\n{\n"
        "        if (!muse_console_getc(&c) || c != '>') {\n"
        "            continue;   /* the bench keys need Muse: ignored */\n"
        "        }\n"
        "}\n"
        "void muse_input_set_console_hook(bool (*hook)(const char *line))\n"
        "{\n"
        "    s_console_hook = hook;\n"
        "}\n",
    )
    return esp32.parent


def test_integrate_is_idempotent_and_checkable(tmp_path):
    root = fake_muse(tmp_path)
    with pytest.raises(integrate.IntegrationError, match="尚未完成"):
        integrate.integrate(root, check_only=True)

    first = integrate.integrate(root)
    assert "app-config.json" in first["changed"]
    schema = json.loads((root / "esp32/app-config.json").read_text(encoding="utf-8"))
    token = next(field for field in schema["precheck_fields"] if field["key"] == "sdk_token")
    assert token["secret"] is True and token["required"] is True and "default" not in token
    source = (root / "esp32/components/muse/muse_input.c").read_text(encoding="utf-8")
    assert "read_json_line();" in source
    assert "if (c == 0x7b && s_json_line_hook)" in source
    assert "read_json_line();\n            continue;" in source

    assert integrate.integrate(root, check_only=True)["changed"] == []
    assert integrate.integrate(root)["changed"] == []


def test_integrate_keeps_extra_fields_and_rejects_token_default(tmp_path):
    root = fake_muse(tmp_path)
    schema_path = root / "esp32/app-config.json"
    write(
        schema_path,
        json.dumps(
            {
                "app_id": "custom-muse",
                "schema_version": 2,
                "precheck_fields": [
                    {"key": "wifi_ssid", "name": "Wi-Fi", "type": "string", "required": True},
                    {"key": "sdk_token", "name": "Token", "type": "string", "secret": True, "required": False},
                ],
            }
        ),
    )
    integrate.integrate(root)
    schema = json.loads(schema_path.read_text(encoding="utf-8"))
    assert schema["app_id"] == "custom-muse"
    assert schema["schema_version"] == 2
    assert [field["key"] for field in schema["precheck_fields"]] == ["wifi_ssid", "sdk_token"]
    assert schema["precheck_fields"][1]["required"] is True

    write(
        schema_path,
        json.dumps(
            {
                "app_id": "custom-muse",
                "schema_version": 1,
                "precheck_fields": [
                    {"key": "sdk_token", "type": "string", "secret": True, "required": True, "default": "mgst_no"}
                ],
            }
        ),
    )
    with pytest.raises(integrate.IntegrationError, match="严禁设置 default"):
        integrate.integrate(root)


def test_integrate_fails_when_anchor_is_missing(tmp_path):
    root = fake_muse(tmp_path)
    (root / "esp32/main/app.c").write_text("#include \"identity.h\"\n", encoding="utf-8")
    with pytest.raises(integrate.IntegrationError, match="锚点匹配失败"):
        integrate.integrate(root)
