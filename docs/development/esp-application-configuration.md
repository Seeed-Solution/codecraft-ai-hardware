# ESP-IDF application configuration

Every maintained ESP-IDF example serves the same bidirectional application
console after startup. Each application owns one `app-config.json` beside its
CMakeLists.txt. The Target dependency graph carries the shared
`platforms/esp-idf/components/codecraft_config` component into independent
exports. Call `codecraft_config_start()` at the start of `app_main` and read
the application's committed settings with `codecraft_config_get_integer()`
and `codecraft_config_get_string()`. The L2 `config_demo` reads its scan
interval and optional configured SSID filter at runtime. Its synthetic provisioning fields do not connect to a
Wi-Fi network or call an external API.

## Application declaration

```json
{
  "app_id": "example.weather_report",
  "schema_version": 1,
  "precheck_fields": [
    {"key":"wifi_ssid","name":"Wi-Fi SSID","type":"string","required":false,"max_bytes":32},
    {"key":"api_token","name":"API token","type":"string","secret":true,"required":true},
    {"key":"report_interval_s","name":"Scan interval (seconds)","type":"integer","default":60,"minimum":1,"maximum":3600}
  ]
}
```

An empty field list is valid. Field names are display labels. Keys are unique,
start with an ASCII letter and contain only letters, digits and underscores.
Signed integers must fit the JavaScript safe-integer range. Optional `minimum`
and `maximum` constrain integer fields inclusively. Optional `max_bytes`
constrains strings by their UTF-8 byte length (1–8192). The build and release
checks require the initial record of all defaults, including metadata and its
terminating NUL, to fit in 8192 bytes. The same record limit applies when
merging user values into NVS. Secret fields cannot declare a default. Publish field definitions only. Keep real user
values, serial captures and credentials outside version control.

`wifi_ssid` and `wifi_password` default to optional. An open network, or a
device that provisions Wi-Fi later, must not be blocked by a required empty
password. Other fields keep the author's declared `required`. Missing
`required` is optional in this schema.

Mark a field `"required": true` when the application cannot do its job without
it. This applies to every kind of field, not only secrets: an API key, a private
service address, a city or station name, an integer parameter. The Hub flash
dialog lets the installer proceed with an optional field left empty, which
produces a device that flashes successfully and then fails at runtime. Ask for
each field: if it is left empty, does the application still work? If not, it is
`required: true`. This is mandatory for every credential the application itself
uses to call a third-party or private service (for example a DeepSeek, OpenAI or
weather API key).

Only these stay optional: `wifi_ssid`, `wifi_password`, the four official keys
below, settings that have a usable `default`, and fields the application really
runs without. Secret fields cannot declare a default, so a secret the
application needs is always `required: true`. Do not write `"required": false`
on every field to make the dialog easier to pass. `firmware merge` reports a
`warnings` entry for every field that is not required, has no `default` and is
not in the optional list above; the warning never blocks the release, so review
each one and either mark the field required or keep it optional on purpose.

Official CodeCraft Hub applications that call the Device API must declare the
runtime keys `api_origin`, `device_eui`, `device_key` and `org_id` in
`precheck_fields` so Hub can write them after flashing. Do not mark them
required for a web user, and do not tell the installer to type them into the
Hub dialog. `firmware merge` rejects a release whose image contains an official
Device API path and is missing any of those four keys. `sensecraft_capabilities`
belongs only on the Hub `flash-firmware` block (`LLM`, `ASR`, `TTS`,
`Image generation`); this `app-config.json` must not contain that field.
Private services must not emit those official capability values. After import,
`sensecraft-cli firmware import-release` adds the Hub capability list when the
four official keys are present, and rejects the same missing-key case. Confirm
the installed CLI lists `import-release` before generating the Hub application.

The build embeds the declaration and serial settings into the application
image. Firmware planning compares the embedded declaration with the source.
The released manifest derives `post_flash_config`, `precheck_fields`,
`flash_baud_rate` and `app_config_sha256` from the compiled bytes. Offline
verification checks these fields against the declared application segment.
The schema digest is SHA-256 over UTF-8 compact JSON with sorted object keys;
array order is preserved. The separate image digest covers the entire BIN.

## Serial contract

Send one UTF-8 JSON object per LF-terminated line, at most 8192 bytes before
the newline. Each request contains a nonempty string `id` of at most 96 bytes
and an `op`. A response echoes the ID and includes `ok`. Hosts discard startup
logs and lines with other IDs. A malformed frame without a usable request ID
can be dropped. On a valid request, inspect the result before retrying.

| Operation | Request and result |
| --- | --- |
| `config.info` | Returns `protocol = serial-json-v2`, `app_id`, `schema_version`, and a new `boot_id` per startup. Check identity before sending configuration. |
| `config.set` | Send a `values` object. Merge only the named fields, reject the entire update for unknown keys, invalid types, or missing required values. A successful NVS commit returns `saved = true` and the current `config_revision`. Resending identical values is idempotent. |
| `config.get` | Returns `values` for nonsecret fields, `secrets_set` booleans for secret fields and `config_revision`. The application's local accessor can read its own secrets. |
| Errors | `ok = false` with `error` such as `invalid_fields`, `save_failed`, `storage_unavailable` or `unknown_operation`. |

The NVS namespace is derived from the stable application ID. A single blob
binds the full application ID, schema version, revision and typed values.
Partial validation failures preserve the previous revision. On storage
corruption, identity mismatch or a different schema version, the service
keeps the identity handshake available and rejects reads/writes. An application
schema change needs an explicit migration or reprovisioning decision.
For pre-release L2 demos, a saved SSID over 32 bytes or an interval outside
1–3600 seconds requires reprovisioning before the updated demo can use that record.
A normal reboot retains NVS. Full-image writes can overwrite it. Preserving
settings across an upgrade requires a compatible layout and unchanged NVS
sectors. This protocol does not itself authenticate a physically connected host
or encrypt Flash.

### Shared console

Firmware that already reads its console with its own line reader (the Muse
Gadget SDK does, for `>sdk_token=` and its bench commands) must not also run
`codecraft_config_start()`: two tasks reading one port split each line between
them, so neither receives it whole. Such firmware sets
`CODECRAFT_CONFIG_SHARED_CONSOLE` and `CODECRAFT_CONFIG_FLASH_BAUD` before
`project()` in its top-level `CMakeLists.txt`, keeps `app-config.json` in its
project directory, and calls `codecraft_config_start_shared()` once storage is
initialised. Its reader passes every complete line that starts with `{` to
`codecraft_config_handle_line()`, which answers on stdout and returns `false` for
a line that is not a request, so the firmware keeps its own commands. The
component then installs no console driver and starts no task; the descriptor's
`baud_rate` follows the configured UART console, or 115200 for USB
Serial/JTAG. A reader that treats single bytes as commands must collect the
whole `{` line before acting on any byte of it.

Muse Gadget firmware is integrated in a local SDK checkout, not by editing a
remote Muse repository:

```sh
python3 platforms/esp-idf/muse_gadget/integrate.py /path/to/muse-gadget-sdk
python3 platforms/esp-idf/muse_gadget/integrate.py --check /path/to/muse-gadget-sdk
```

The script is idempotent. It keeps any extra fields already declared in
`app-config.json`, and it rejects an `sdk_token` field that carries a default
or a value. `sdk_token` is still required, secret, and limited to 64 bytes.
After `config.set` stores a new token, the firmware copies it into Muse
identity storage and restarts, because Muse reads that token only at boot.
An invalid `mgst_` token is rejected with `invalid_fields` before it is saved.

## Board bindings and acceptance

| ESP-IDF Target | Application transport | Build variants |
| --- | --- | --- |
| wio-tracker-l2 | Native USB Serial/JTAG | Default |
| xiao-s3-147 | Native USB Serial/JTAG | Default |
| respeaker-lite | Native USB Serial/JTAG | Default |
| reterminal-sticky | UART console via the USB connector | Default |
| reterminal-e1001 | UART console via the USB connector | Default |
| reterminal-e1002 | UART console via the USB connector | Default |
| sensecap-indicator | UART console via the USB connector | DX and GX |
| sensecap-watcher | ESP interface on the bottom USB-C connector | Default |
| reterminal-d1001 | Native USB Serial/JTAG | Default |

The Target firmware profile explicitly selects `config_transport`. On reSpeaker Lite the USB driver receives commands while the existing primary UART console remains available. The application UART uses the console rate selected by ESP-IDF. Native USB
declares a nominal 115200 baud. The programming rate is a separate Target
firmware setting. Verify new board bindings against the Device knowledge and
actual wired interface. The XIAO, reSpeaker and reTerminal D1001 bindings use the documented
native USB console. D1001 follows Seeed's factory `CONFIG_ESP_CONSOLE_USB_SERIAL_JTAG` selection and the USB Type-C connector in the getting-started guide. For E1001 and E1002 the vendor schematics connect the
USB-to-UART bridge to the ESP. The Watcher exposes two serial interfaces;
choose the ESP endpoint on the bottom connector.

- [E1001 schematic](https://files.seeedstudio.com/wiki/reterminal_e10xx/res/202004307_reTerminal_E1001_V1.0_SCH_250805.pdf)
- [E1002 schematic](https://files.seeedstudio.com/wiki/reterminal_e10xx/res/202004321_reTerminal_E1002_V1.0_SCH_250805.pdf)
- [Watcher development interfaces](https://wiki.seeedstudio.com/build_watcher_development_environment/)

Run the static gate, native example/variant validation with clean exports,
and firmware plan/merge/verify. The native host protocol tests require
`pkg-config` and `libcjson-dev` on Debian, or set `CODECRAFT_CJSON_ROOT` to
the full path containing the locked component's `cJSON.c` and `cJSON.h`.
Keep build and physical results separate. Each board needs a source-bound
record of the actual revision, serial interface, app identity, reboot,
readback, secret redaction, and continued example behavior. Zero-field
examples must answer info/get, accept the empty update, and reject other keys.
Use a configurable acceptance application for persistence tests and record
the installed firmware identity. Hardware coverage requires those observations.
