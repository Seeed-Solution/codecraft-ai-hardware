English · [简体中文](README.zh_CN.md)

# Wio Tracker L2_Pro native target

Activate ESP-IDF 6.0.2 for ESP32-S3. From the repository root, export the
standalone example and build it with its source lock.

```sh
codecraft new --target esp-idf/wio-tracker-l2 --example wifi_scan --output projects/l2-scan
codecraft lock-project projects/l2-scan --toolchain
codecraft build-project projects/l2-scan
```

The example initializes a station, scans once, reports the AP count over USB
Serial/JTAG and releases the station. Zero is a valid result. It uses the default
ESP-IDF partition layout. Flashing this standalone application replaces the
installed application and may overwrite existing firmware data. For operations
on an L2_Pro running Meshtastic, use the [device guide](../reference/meshtastic.md).

The `config_demo` example runs periodic Wi-Fi scans. Use the application
protocol to change `report_interval_s` and verify it after a restart. The
demonstration stores synthetic string, secret and integer fields in NVS.
See the [configuration contract](../../../docs/development/esp-application-configuration.md).
