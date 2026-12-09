---
name: codecraft-capabilities-mqtt
description: Plan Gadgets MQTT client identity, topics, and subscribe filters for a device or user. Use when preparing an uplink or downlink connection to the Gadgets MQTT broker. Credential commands stay in sensecraft-cli; this skill does not operate that CLI or open a broker connection.
metadata:
  version: "1.0.1"
  api-version: "v1"
---

# Gadgets MQTT connection planning

Use this skill to build a client identity and a topic for one device or one user. The planner runs locally. It does not connect to a broker, publish a message, or accept a password.

## Broker endpoints

The Gadgets MQTT broker is hosted at `codecraft-gadgets-broker.seeed.cc`. Two transports are available and both require authentication:

| Transport | URL | Use |
| --- | --- | --- |
| MQTTS over TLS | `mqtts://codecraft-gadgets-broker.seeed.cc:8883` | Native MQTT clients on devices and hosts |
| WSS | `wss://codecraft-gadgets-broker.seeed.cc:8084/mqtt` | Browser and restricted-network clients |

Port 8883 carries MQTT over TLS directly. Port 8084 carries MQTT over a TLS WebSocket, and the WebSocket path is `/mqtt`; a handshake against `/` or an absent path does not reach the MQTT layer. The certificate is issued for `*.seeed.cc` by GoDaddy and is valid through 2027-05-12, so ordinary CA verification succeeds.

Neither endpoint accepts anonymous connections. An unauthenticated attempt on 8883 is refused with `not authorised`, and 8084 completes the WebSocket upgrade but returns CONNACK code 5. Use the `client_id`, `username`, and password this planner selects; authenticated acceptance was not exercised here because the repository holds no credentials. These endpoints were confirmed by live connection tests on 2026-12-09; they are not inferred from a naming convention. Broker capacity, quota, session-expiry, and retained-message behaviour remain unconfirmed.

## Credentials

The user password is the saved Access Key, not `key_id`. The device password is `device_key`, not the devkit `token`. One device uses one fixed client ID; a later connection with that same client ID replaces the earlier one. A user connection uses a new client ID every time.

How to sign in, read the active organization ID, and read a device EUI or key is documented in the SenseCraft CLI project: <https://github.com/Seeed-Solution/sensecraft-cli>. This package does not wrap that CLI and does not repeat its commands. Keep Access Keys and device keys outside this package, command-line arguments, prompts, and logs.

`scripts/device_api.py` is the shared cloud-package helper distributed with every capability package. It is not the MQTT entry point and must not receive MQTT passwords.

## Plan a connection

Run this from the installed skill directory with Python 3.10+. `--business` is the path after the direction. Use an empty string when the topic ends at the direction. QoS is 0 or 1.

```bash
python3 scripts/plan.py \
  --role device \
  --org-id "<org_id>" \
  --device-eui "<device_eui>" \
  --direction uplink \
  --business telemetry \
  --qos 0
```

A device publishes `uplink` and subscribes `downlink`. A user publishes `downlink` and subscribes `uplink`. Publish topics are concrete. `+` and `#` are allowed only in subscribe filters: after `downlink` for that device, or after `<org_id>` for a user. A user may use `+` as the whole device-EUI level when subscribing.

The command prints one JSON object and does not include a password. `password_source` names which external value to use. `credential_reference` points at the SenseCraft CLI project. A nonzero exit means no plan was produced. Do not retry by changing identity to bypass a rejected topic.

## Limits

- The topic template is `gadgets/v1/<org_id>/<device_eui>/{uplink|downlink}/<business>`. The first five levels are fixed. Business may occupy at most 123 more levels, and the whole topic at most 128 levels and 65535 bytes.
- A single MQTT packet is at most 1MB. This planner does not accept a payload, so it does not measure that limit.
- Planned text avoids MQTT 5.0 control characters, so the same topic also fits MQTT 3.1.1.
- A concrete device EUI is 16 uppercase hexadecimal characters.
- This host plan does not establish firmware support or a live broker session.
