"""Run the firmware's configuration state machine against the real cJSON implementation."""
import os
from pathlib import Path
import shlex
import subprocess
import sys

HERE = Path(__file__).resolve().parent
SRC = HERE.parents[4] / "platforms/esp-idf/components/codecraft_config/src"


def test_configuration_protocol(tmp_path):
    source = os.environ.get("CODECRAFT_CJSON_ROOT")
    if source:
        flags = ["-I" + source, str(Path(source) / "cJSON.c")]
    else:
        flags = shlex.split(subprocess.check_output(
            ["pkg-config", "--cflags", "--libs", "libcjson"], text=True))
    exe = tmp_path / "configuration-cases"
    subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-I" + str(SRC),
                    str(HERE / "protocol_cases.c"), str(SRC / "protocol.c"), *flags,
                    "-lm", "-o", str(exe)], check=True)
    subprocess.run([str(exe)], check=True)


def _cjson_flags():
    source = os.environ.get("CODECRAFT_CJSON_ROOT")
    if source:
        return ["-I" + source, str(Path(source) / "cJSON.c")]
    return shlex.split(subprocess.check_output(
        ["pkg-config", "--cflags", "--libs", "libcjson"], text=True))


def test_shared_console_mode(tmp_path):
    """共享串口模式：宿主固件（如 Muse Gadget SDK）自己读串口时，组件不能再装驱动或起读取任务。"""
    stubs = tmp_path / "stubs"
    for header in ["esp_err.h", "esp_random.h", "nvs.h", "nvs_flash.h", "sdkconfig.h",
                   "driver/uart.h", "driver/uart_vfs.h", "driver/usb_serial_jtag.h",
                   "driver/usb_serial_jtag_vfs.h", "freertos/FreeRTOS.h", "freertos/semphr.h",
                   "freertos/task.h"]:
        path = stubs / header
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(f'#include "{HERE / "host_stubs.h"}"\n')
    exe = tmp_path / "shared-console-cases"
    subprocess.run(["cc", "-std=gnu11", "-Wall", "-Wextra", "-Werror", "-DCC_CONFIG_USB=0",
                    "-I" + str(stubs), "-I" + str(SRC), "-I" + str(SRC.parent / "include"),
                    str(HERE / "shared_console_cases.c"), str(SRC / "config.c"),
                    str(SRC / "protocol.c"), *_cjson_flags(), "-lm", "-o", str(exe)], check=True)
    subprocess.run([str(exe)], check=True)
    subprocess.run([str(exe), "own"], check=True)


def test_standalone_cmake_declaration_preflight(tmp_path):
    import json

    script = tmp_path / "validate.cmake"
    script.write_text(f'include("{SRC.parent / "check_schema.cmake"}")\n'
                      'file(READ "${SCHEMA_FILE}" declaration)\n'
                      f'cc_config_validate_schema("${{declaration}}" "${{SCHEMA_FILE}}" "{sys.executable}")\n')
    schema = tmp_path / "app-config.json"
    field = {"key": "interval", "type": "integer", "name": "Interval", "default": 30}
    string = {"key": "ssid", "name": "SSID", "type": "string"}
    record = {"app_id": "demo", "schema_version": 1, "revision": 1, "values": {"ssid": ""}}
    remaining = 8192 - 1 - len(json.dumps(record, separators=(",", ":")).encode())
    for fields, valid in [([], True), ([field], True), ([field, field], False),
                          ([dict(field, secret=True)], False),
                          ([dict(field, default=9007199254740992)], False),
                          ([dict(field, default="30")], False),
                          ([dict(field, minimum=30, maximum=30)], True),
                          ([dict(field, maximum=29)], False), ([dict(field, minimum=31)], False),
                          ([dict(field, minimum=20, maximum=10)], False),
                          ([dict(field, max_bytes=32)], False), ([dict(string, minimum=1)], False),
                          ([dict(string, max_bytes=4, default="éé")], True),
                          ([dict(string, max_bytes=3, default="éé")], False),
                          ([dict(string, default="a" * remaining)], True),
                          ([dict(string, default="a" * (remaining + 1))], False),
                          ([dict(string, default='"' * 4500)], False)]:
        schema.write_text(json.dumps({"app_id": "demo", "schema_version": 1, "precheck_fields": fields}))
        result = subprocess.run(["cmake", "-DSCHEMA_FILE=" + str(schema), "-P", str(script)],
                                capture_output=True, text=True)
        assert (result.returncode == 0) == valid, result.stderr
    for raw in [
        '{"key":"x","name":"X","type":"integer","minimum":-0}',
        '{"key":"x","name":"X","type":"string","secret":true,"secret":false,"default":"invalid"}',
        json.dumps({"key":"x","name":"X","type":"string","default":"a" + chr(0) + "b"}),
    ]:
        schema.write_text('{"app_id":"demo","schema_version":1,"precheck_fields":[' + raw + ']}')
        result = subprocess.run(["cmake","-DSCHEMA_FILE=" + str(schema),"-P",str(script)], capture_output=True)
        assert result.returncode != 0
