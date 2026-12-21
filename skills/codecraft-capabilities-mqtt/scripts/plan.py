#!/usr/bin/env python3
"""Plan a Gadgets MQTT identity and topic locally.

This command does not connect to a broker and does not accept a password.
Organization and device credential commands belong to sensecraft-cli.
"""
import argparse
import json
import secrets
import sys

sys.dont_write_bytecode = True

CREDENTIAL_REFERENCE = "https://github.com/Seeed-Solution/sensecraft-cli"
MAX_TOPIC_BYTES = 65535
MAX_LEVELS = 128
MAX_BUSINESS_LEVELS = 123
MAX_ID_BYTES = 65535
HEX = set("0123456789ABCDEF")


class SkillError(Exception):
    pass


def fail(message):
    raise SkillError(message)


def controls(text):
    return any(ord(ch) <= 0x1F or 0x7F <= ord(ch) <= 0x9F for ch in text)


def require_level(text, label):
    if text == "" or "/" in text or controls(text):
        fail(f"{label} must be one non-empty topic level without control characters.")


def concrete_eui(text):
    if len(text) != 16 or any(ch not in HEX for ch in text):
        fail("A concrete device EUI must be 16 uppercase hexadecimal characters.")


def business_levels(business, subscribe):
    if business == "":
        return []
    if business.startswith("/") or business.endswith("/") or "//" in business:
        fail("business contains an empty topic level.")
    levels = business.split("/")
    for index, level in enumerate(levels):
        if level == "" or controls(level):
            fail("business contains an empty topic level or a control character.")
        wildcard = "+" in level or "#" in level
        if not subscribe:
            if wildcard:
                fail("A publish topic cannot contain + or #.")
            continue
        if level == "#":
            if index != len(levels) - 1:
                fail("# must be the final subscribe level and occupy that whole level.")
        elif level == "+":
            continue
        elif wildcard:
            fail("+ and # must each occupy a whole subscribe level.")
    return levels


def plan(role, org_id, device_eui, direction, business, qos):
    if role not in ("device", "user") or direction not in ("uplink", "downlink"):
        fail("role must be device or user, and direction must be uplink or downlink.")
    if qos not in (0, 1):
        fail("QoS must be 0 or 1.")
    require_level(org_id, "org_id")
    if "+" in org_id or "#" in org_id:
        fail("org_id cannot contain a wildcard.")
    subscribe = (role == "device" and direction == "downlink") or (
        role == "user" and direction == "uplink"
    )
    if device_eui == "+":
        if not (role == "user" and subscribe):
            fail("+ is only a user subscribe filter in the device EUI level.")
    else:
        require_level(device_eui, "device_eui")
        if "+" in device_eui or "#" in device_eui:
            fail("+ and # must each occupy a whole subscribe level.")
        concrete_eui(device_eui)
    levels = ["gadgets", "v1", org_id, device_eui, direction, *business_levels(business, subscribe)]
    if len(levels) > MAX_LEVELS or len(levels) - 5 > MAX_BUSINESS_LEVELS:
        fail("topic exceeds 128 levels or 123 business levels.")
    topic = "/".join(levels)
    if topic.startswith("$") or len(topic.encode()) > MAX_TOPIC_BYTES:
        fail("topic exceeds 65535 bytes or uses a reserved topic prefix.")
    if role == "device":
        client_id = f"device-{org_id}-{device_eui}"
        username = device_eui
        password_source = "device_key"
    else:
        client_id = f"org-{org_id}-{secrets.randbelow(1_000_000):06d}"
        username = f"org-{org_id}"
        password_source = "access_key"
    for label, value in (("client_id", client_id), ("username", username)):
        if len(value.encode()) > MAX_ID_BYTES or controls(value):
            fail(f"{label} exceeds the MQTT identity length or character limit.")
    return {
        "client_id": client_id,
        "credential_reference": CREDENTIAL_REFERENCE,
        "password_source": password_source,
        "protocol": "mqtt",
        "qos": qos,
        "topic": topic,
        "topic_use": "subscribe" if subscribe else "publish",
        "username": username,
    }


def main():
    parser = argparse.ArgumentParser(
        description=(
            "Plan a Gadgets MQTT client identity and topic. "
            "This command does not connect to a broker and does not accept a password. "
            "Credential commands are documented at "
            + CREDENTIAL_REFERENCE
            + "."
        )
    )
    parser.add_argument("--role", required=True, choices=("device", "user"))
    parser.add_argument("--org-id", required=True)
    parser.add_argument("--device-eui", required=True)
    parser.add_argument("--direction", required=True, choices=("uplink", "downlink"))
    parser.add_argument("--business", required=True)
    parser.add_argument("--qos", required=True, type=int)
    args = parser.parse_args()
    print(
        json.dumps(
            plan(args.role, args.org_id, args.device_eui, args.direction, args.business, args.qos),
            ensure_ascii=False,
            separators=(",", ":"),
        )
    )


if __name__ == "__main__":
    try:
        main()
    except SkillError as error:
        print(error, file=sys.stderr)
        raise SystemExit(1)
