"""Offline MQTT planner checks. No broker connection and no credentials."""
import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
SKILL = ROOT / "skills/codecraft-capabilities-mqtt"
PLAN = SKILL / "scripts/plan.py"
ORG = "100000000000001"
EUI = "2CF7F1C044880001"
REFERENCE = "https://github.com/Seeed-Solution/sensecraft-cli"


def run(*arguments, env=None):
    return subprocess.run(
        [sys.executable, str(PLAN), *arguments],
        capture_output=True,
        text=True,
        env=env,
        timeout=10,
    )


def plan(role, direction, business, qos="0", org_id=ORG, device_eui=EUI, env=None):
    return run(
        "--role", role,
        "--org-id", org_id,
        "--device-eui", device_eui,
        "--direction", direction,
        "--business", business,
        "--qos", qos,
        env=env,
    )


def payload(result):
    assert result.returncode == 0, result.stderr
    assert result.stderr == ""
    return json.loads(result.stdout)


def test_device_and_user_plans_match_topic_rules():
    contract = json.loads((SKILL / "contract.json").read_text())
    expected_keys = set(contract["operations"]["plan"]["output"]["properties"])
    device = payload(plan("device", "uplink", "sensor/temperature", "0"))
    assert set(device) == expected_keys
    assert device["client_id"] == f"device-{ORG}-{EUI}"
    assert device["username"] == EUI
    assert device["password_source"] == "device_key"
    assert device["topic"] == f"gadgets/v1/{ORG}/{EUI}/uplink/sensor/temperature"
    assert device["topic_use"] == "publish"
    assert device["qos"] == 0
    assert device["protocol"] == "mqtt"
    assert device["credential_reference"] == REFERENCE
    assert "password" not in device

    user = payload(plan("user", "downlink", "cmd/reboot", "1"))
    assert re.fullmatch(rf"org-{ORG}-[0-9]{{6}}", user["client_id"])
    assert user["username"] == f"org-{ORG}"
    assert user["password_source"] == "access_key"
    assert user["topic"] == f"gadgets/v1/{ORG}/{EUI}/downlink/cmd/reboot"
    assert user["topic_use"] == "publish"
    assert user["qos"] == 1
    assert "password" not in user

    help_text = run("--help")
    assert help_text.returncode == 0
    for flag in contract["client"]["operations"]["plan"]["arguments"].values():
        assert flag in help_text.stdout
    assert REFERENCE in help_text.stdout
    assert list(SKILL.rglob("__pycache__")) == []


def test_wildcards_are_limited_to_subscribe_filters():
    device_all = payload(plan("device", "downlink", "#"))
    assert device_all["topic_use"] == "subscribe"
    assert device_all["topic"] == f"gadgets/v1/{ORG}/{EUI}/downlink/#"
    command = payload(plan("device", "downlink", "cmd/+"))
    assert command["topic"] == f"gadgets/v1/{ORG}/{EUI}/downlink/cmd/+"
    org_wide = payload(plan("user", "uplink", "#", device_eui="+"))
    assert org_wide["topic"] == f"gadgets/v1/{ORG}/+/uplink/#"
    assert org_wide["topic_use"] == "subscribe"
    one_business = payload(plan("user", "uplink", "telemetry", device_eui="+"))
    assert one_business["topic"] == f"gadgets/v1/{ORG}/+/uplink/telemetry"

    rejected = [
        plan("device", "uplink", "+"),
        plan("device", "uplink", "cmd#"),
        plan("device", "downlink", "#", device_eui="+"),
        plan("user", "downlink", "cmd", device_eui="+"),
        plan("user", "uplink", "cmd#"),
        plan("user", "uplink", "#/cmd"),
        plan("device", "downlink", "cmd/#/extra"),
        plan("user", "uplink", "a+b", device_eui="+"),
    ]
    for result in rejected:
        assert result.returncode != 0, result.stdout
        assert result.stdout == ""


def test_rejects_invalid_topics_before_any_network():
    secret = "SECRET_CANARY_DEVICE_KEY"
    env = {
        "PATH": os.environ.get("PATH", ""),
        "PYTHONDONTWRITEBYTECODE": "1",
        "CODECRAFT_API_ORIGIN": "http://127.0.0.1:9",
        "CODECRAFT_DEVICE_FILE": secret,
        "ACCESS_KEY": secret,
    }
    accepted = plan("device", "uplink", "", env=env)
    body = payload(accepted)
    assert secret not in accepted.stdout + accepted.stderr
    assert body["topic"] == f"gadgets/v1/{ORG}/{EUI}/uplink"

    too_many = plan("device", "uplink", "/".join(["level"] * 124), env=env)
    assert too_many.returncode != 0 and too_many.stdout == ""
    for result in (
        plan("device", "uplink", "telemetry", qos="2", env=env),
        plan("device", "uplink", "telemetry", org_id="", env=env),
        plan("device", "uplink", "telemetry", device_eui=EUI.lower(), env=env),
        plan("device", "uplink", "sensor//temperature", env=env),
        plan("device", "uplink", "bad\nlevel", env=env),
        plan("user", "downlink", "cmd", org_id="1000/0001", env=env),
    ):
        assert result.returncode != 0 and result.stdout == ""
        assert secret not in result.stdout + result.stderr
    assert list(SKILL.rglob("__pycache__")) == []
