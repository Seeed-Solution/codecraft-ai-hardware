# Gadgets MQTT connection

The public topic template is:

```text
gadgets/v1/<org_id>/<device_eui>/{uplink|downlink}/<business>
```

`gadgets`, `v1`, `<org_id>`, `<device_eui>`, and the direction each occupy one level. Business after the direction may be empty or may contain more levels. The planner in `scripts/plan.py` is the executable binding. It does not open a network connection.

## Endpoints

| Transport | Endpoint | Notes |
| --- | --- | --- |
| MQTTS | `mqtts://codecraft-gadgets-broker.seeed.cc:8883` | MQTT over TLS on a single TCP connection |
| WSS | `wss://codecraft-gadgets-broker.seeed.cc:8084/mqtt` | MQTT over TLS WebSocket; path `/mqtt` is required |

Both ports belong to the same host and both refuse unauthenticated access, which places the authentication boundary at the broker rather than at the transport. Authenticated acceptance on either port was not exercised, because this repository holds no credentials: 8883 refuses an anonymous CONNECT with `not authorised`, and 8084 completes the WebSocket upgrade and then returns CONNACK code 5. One credential set therefore is expected to work on both, but that has not been measured. Only 8883 is a bare MQTT listener; 8084 speaks WebSocket framing, so an MQTT client must be configured for WebSocket transport rather than dialing it as plain MQTT over TLS.

The server certificate is issued to `*.seeed.cc` by GoDaddy TLS Intermediate CA DV - R1v1 and expires on 2027-05-12. Standard CA verification succeeds, so no insecure-verification flag is needed. These endpoints were verified by live connection on 2026-12-09; broker quotas, maximum concurrent sessions, session expiry, and retained-message behaviour were not measured.

## Identity

| Role | Client ID | Username | Password source | Publishes | Subscribes |
| --- | --- | --- | --- | --- | --- |
| Device | `device-<org_id>-<device_eui>` | `<device_eui>` | `device_key` | `uplink` | `downlink` |
| User | `org-<org_id>-<six decimal digits>` | `org-<org_id>` | saved Access Key | `downlink` | `uplink` |

The six-digit user suffix is generated again for every plan. The same device client ID identifies one device connection; a new connection using it replaces the previous one.

The user password is the Access Key saved at login, not `key_id`. The device password is `device_key`, not the `token` returned beside it. This package does not read or print either secret.

Command syntax, login, organization selection, and device-key retrieval belong to the SenseCraft CLI project: <https://github.com/Seeed-Solution/sensecraft-cli>. Do not copy those commands into this repository.

## Topic rules

Publish topics name every level and do not contain `+` or `#`.

A device may use wildcards only after its own `downlink`. A user may use wildcards only after `<org_id>`, including `+` as the entire device-EUI level when subscribing to `uplink`. `+` must occupy one whole level. `#` must be the final level and occupy that whole level. `#` and `+` do not match a topic whose first character is `$`. This template starts with `gadgets`, so a planned topic is not a reserved `$` topic.

Do not leave an empty level. `//` shifts the direction and the business.

Examples, with organization `100000000000001` and EUI `2CF7F1C044880001`:

```text
gadgets/v1/100000000000001/2CF7F1C044880001/uplink/telemetry
gadgets/v1/100000000000001/2CF7F1C044880001/uplink/sensor/temperature
gadgets/v1/100000000000001/2CF7F1C044880001/downlink/#
gadgets/v1/100000000000001/2CF7F1C044880001/downlink/cmd/+
gadgets/v1/100000000000001/+/uplink/#
gadgets/v1/100000000000001/2CF7F1C044880001/downlink/cmd/reboot
```

## Length and characters

Clients may use MQTT 3.1.1 or MQTT 5.0. Planned topics follow the stricter MQTT 5.0 character rules: UTF-8, no U+0000, and no U+0001–U+001F or U+007F–U+009F.

- A topic is at most 65535 bytes and 128 levels. The fixed prefix uses 5 levels, so business uses at most 123 levels.
- One MQTT packet is at most 1MB. The planner does not accept a payload.
- Client ID and Username are at most 65535 bytes.
- QoS is 0 or 1.

## Result

`plan` prints one JSON object:

| Field | Meaning |
| --- | --- |
| `client_id` | Device or user client ID |
| `username` | MQTT username |
| `password_source` | `device_key` or `access_key`; the secret itself is absent |
| `topic` | Concrete publish topic or subscribe filter |
| `topic_use` | `publish` or `subscribe` |
| `qos` | 0 or 1 |
| `protocol` | `mqtt` |
| `credential_reference` | SenseCraft CLI project for credential commands |

A rejected plan exits nonzero and prints no JSON. Do not automatically retry, and do not substitute another organization or device to bypass validation.
