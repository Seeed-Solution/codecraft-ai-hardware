# SenseCAP Watcher realtime ASR firmware

Use this reference when building speech recognition on a SenseCAP Watcher with ESP-IDF. Start from the bundled push-to-talk firmware instead of writing microphone capture or the realtime protocol from scratch. It holds the wheel to stream microphone audio to a [realtime session](realtime.md) and prints transcripts on the USB serial console.

## Bundled files

| File | Purpose |
|---|---|
| [main.c](../assets/sensecap-watcher/main/main.c) | Wi-Fi, session creation, WebSocket authentication, 100 ms PCM streaming, transcript and terminal event handling |
| [CMakeLists.txt](../assets/sensecap-watcher/main/CMakeLists.txt) | Application component requirements |
| [idf_component.yml](../assets/sensecap-watcher/main/idf_component.yml) | Managed component versions |
| [Kconfig.projbuild](../assets/sensecap-watcher/main/Kconfig.projbuild) | Wi-Fi, API origin, EUI and DeviceKey settings, all empty by default |
| [sdkconfig.defaults.append](../assets/sensecap-watcher/sdkconfig.defaults.append) | Required configuration to append to the example defaults: 16384-byte main task stack and the large single-app partition table |
| [device_auth.h](../assets/device_auth.h) | Device authorization header helper |

Keep this firmware's behavior: microphone audio comes from the Watcher BSP (`bsp_audio_init()`, `bsp_audio_get_mic()`, `esp_codec_dev_read()`), and the wheel press comes from `bsp_knob_button_pressed()`. Do not reconfigure the codec, I2S channels or microphone gain in the application. Add application behavior around `run_session()` rather than replacing its protocol handling.

## Create the application

These steps run on the development workstation. The Watcher needs Wi-Fi with Internet access, plus its EUI, DeviceKey and the API origin from [device onboarding](onboarding.md).

1. From the root of the hardware reference repository checkout, export the Watcher microphone example to a new workspace. Use a pure ASCII directory path:

   ```sh
   codecraft new --target esp-idf/sensecap-watcher --example mic_level --output projects/watcher-ptt-asr
   ```

2. Inside the new workspace, set `EXAMPLE=devices/sensecap-watcher/targets/examples/mic_level`. Replace every file in `$EXAMPLE/main/` with the four files from `assets/sensecap-watcher/main/` in this skill, then copy `assets/device_auth.h` from this skill into `$EXAMPLE/main/`. Append `assets/sensecap-watcher/sdkconfig.defaults.append` from this skill to `$EXAMPLE/sdkconfig.defaults` before the first `reconfigure`. If `$EXAMPLE/sdkconfig` already exists, delete it or apply the same values to it, because ESP-IDF does not re-read defaults into an existing `sdkconfig`.
3. The export contains only the BSP files used by `mic_level`. Copy `bsp/include/bsp_knob.h` and `bsp/src/bsp_knob.c` from the same Target in the reference repository (`devices/sensecap-watcher/targets/`) into the same paths in the workspace. In `$EXAMPLE/bsp.cmake`, add `"src/bsp_knob.c"` to `CODECRAFT_BSP_SOURCES` and `esp_driver_pcnt` to `CODECRAFT_BSP_REQUIRES`.
4. Activate the ESP-IDF version declared by the Target. Refresh the managed dependency lock and enter the device settings with the native tool. Use a build directory outside the workspace:

   ```sh
   idf.py -C "$EXAMPLE" -B /tmp/watcher-ptt-asr-build reconfigure
   idf.py -C "$EXAMPLE" -B /tmp/watcher-ptt-asr-build menuconfig
   ```

   Fill in **Watcher PTT ASR**. For the API origin, reuse the value already configured on this workstation (`CODECRAFT_API_ORIGIN`, for example exported from `$CODECRAFT_WORKDIR/api-origin.env` when such a file exists); if none is configured, follow the [origin lookup](onboarding.md#obtain-the-api-origin) and ask for the environment's origin instead of guessing one. The values are saved to `$EXAMPLE/sdkconfig`, which the workspace ignores. Never commit `sdkconfig`, copy it into a package, or print the DeviceKey.
5. Record the reviewed sources and build:

   ```sh
   codecraft lock-project . --toolchain
   codecraft build-project .
   ```

6. Flash only with authorization for the identified board and port, following the device-test workflow. The Watcher enumerates two USB serial ports. Identify the ESP32-S3 port before flashing by trying each enumerated port:

   ```sh
   esptool --chip esp32s3 --port <port> chip-id
   ```

   Use the port that reports an ESP32-S3; do not flash the other port.

## Expected serial output

After boot and Wi-Fi connection, the console prints `Hold the wheel to start recognition; release to finish`. Each press creates one billable session:

```text
idempotency_key=<32 hex characters>
session_id=<session ID>
partial	<replacement text for the current segment>
final	<completed utterance>
session	billing_status=committed code=200
```

Releasing before the session is ready sends no audio. A press longer than 60 seconds ends at the session audio limit. If the console prints `Session not finished; billing uncertain`, query that session's status from the workstation instead of pressing again to compare results. The firmware never reconnects, replays audio or falls back to file transcription.

## Common failures

| Output | Check |
|---|---|
| `Missing Wi-Fi SSID`, `Missing API origin` or `Missing device EUI or DeviceKey` | Settings in menuconfig |
| `API origin must be https://host without a path` | Remove `/deviceapi`, any path, query or trailing slash |
| `Session creation failed http=401` / `402` / `409` / `429` | Credentials, quota, an unfinished session on this device, or the creation rate limit; see [realtime limits](realtime.md#limits-quota-and-capture-integration) |
| `session_error` with `invalid_ticket` | Ticket expired or was reused; press again to create a new session |
| Transcripts never appear and every frame is silent | Use the Watcher BSP version that restores the microphone's right I2S slot after opening the codec |
| A stack overflow in task main right after `idempotency_key=` | `CONFIG_ESP_MAIN_TASK_STACK_SIZE` is below 16384; apply the bundled `sdkconfig.defaults.append` and reconfigure |
