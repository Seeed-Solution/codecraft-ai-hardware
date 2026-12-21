# Wio Terminal only — rpcWiFi OTA notes

**Scope: Wio Terminal / FQBN `Seeeduino:samd:seeed_wio_terminal` + `Seeed_Arduino_rpcWiFi` (RTL8720DN over eRPC) only.**

Do **not** apply these rules to ESP32-S3 / ESP32-S31 or other stacks. The ESP Arduino/IDF examples in this skill remain correct for those boards; do not copy ESP `NetworkClientSecure` patterns onto Wio.

This file does not claim Hub/Fleet product support for Wio. It only documents rpcWiFi runtime traps that block community OTA check/download/apply on this board.

Product key and version identity are platform rules. See [device integration](device-integration.md).

## Staging backend (Wio)

- Use Arduino `ArduinoOTA` **InternalStorage** (upper flash half; sketch must fit ~245760 bytes typical).
- Do not use ESP `Update` / IDF `esp_ota_*`.
- Persist pending `release_id` / expected version across reboot (e.g. SFUD on onboard QSPI) for `apply_ok` / `apply_fail`.

## Hard RPC / TLS rules (Wio rpcWiFi only — will hang the board)

`WiFiClientSecure` runs mbedtls on the RTL8720 via eRPC. ESP-style calls that are fine on ESP32 are unsafe here.

1. **Never call `setHandshakeTimeout()` before a successful `connect()`.**
   It calls `ssl_set_timeout(sslclient, …)` even when `sslclient == NULL`, RPCs a null handle, and **deadlocks the eRPC client thread**. Serial usually stops just before connect (after `check product=…` / `http POST …`).
   Use `connect(host, port, timeoutMs)` instead (creates `sslclient`, then sets timeout).
2. Prefer raw `WiFiClientSecure` + HTTP/1.0 over `HTTPClient` + many `String` / large `JsonDocument`. FreeRTOS heap ~48KB; Arduino loop runs on eRPC `runClient` (~20KB stack). Keep TLS client and large buffers **static/global**.
3. **`WiFiClientSecure::setTimeout()` is a no-op** in this library. `readBytes()` uses **`Stream::setTimeout`** (default ~1s) → mid-download looks like early EOF. Fix: `static_cast<Stream&>(client).setTimeout(20000)` and/or `available()` + idle timeout while `connected()`.
4. Test-only: skipping `setCACert` may avoid eRPC CA + deep-chain stalls. Production should validate. NTP still required when verifying certs.
5. Do not trust `sbrk`-based free-RAM under FreeRTOS on this core.

## Serial / USB CDC (Wio)

- USB often drops during TLS or on `InternalStorage.apply()` reset. Missing serial ≠ `/check` never ran — use owner `events`.
- Agent shells: prefer a non-TTY serial reader if `miniterm` fails.

## Symptom → cause (Wio)

| Symptom | Likely cause |
| --- | --- |
| Stops after `check product=…` / before connect | `setHandshakeTimeout` (or RPC) with null `sslclient` |
| `/check` OK; download early EOF | Stream 1s timeout — use `Stream::setTimeout` / `available()` |
| New version boots; next check wrong product | Image baked the project slug. Product key is a platform rule; see [device integration](device-integration.md). |
| Serial gone after “applying” | Expected reset; wait for USB, confirm `boot app=` |
| `events` empty while serial shows check start | Hang before TLS left the device, or wrong gateway/creds |

## Minimal connect pattern (Wio only)

```cpp
static WiFiClientSecure gTls;  // off the 20KB client-task stack
// OK
if (!gTls.connect(kApiHost, 443, 45000)) { /* fail */ }
static_cast<Stream &>(gTls).setTimeout(20000);
// BAD on Wio rpcWiFi — hangs before connect:
// gTls.setHandshakeTimeout(45);
```
