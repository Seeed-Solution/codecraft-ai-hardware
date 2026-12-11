# Seeed boards for ESP Board Manager

[简体中文](README.zh_CN.md)

This package contains six standalone ESP32-S3 board definitions for ESP Board Manager (BMGR), including separate GX and DX SenseCAP Indicator assemblies. The [device documents](../devices/AGENTS.md) describe the hardware, vendor sources, and native examples.

## Use in an ESP-IDF project

Add the following dependency to the application's `main/idf_component.yml`.

```yaml
dependencies:
  espressif/esp_board_manager: "^0.7.6"
  seeed_boards:
    path: /path/to/seeed_boards
```

From the application directory, activate ESP-IDF 6.0 and configure the project once to download BMGR. Substitute the board ID you need.

```bash
source /path/to/esp-idf/export.sh
IDF_TARGET=esp32s3 idf.py reconfigure
export IDF_EXTRA_ACTIONS_PATH="$PWD/managed_components/espressif__esp_board_manager"
idf.py bmgr -b seeed_xiao_s3_147
idf.py build
```

To use the board pack directly from a checkout, keep only the BMGR dependency in `main/idf_component.yml` and select the board with `idf.py bmgr -c /path/to/seeed_boards/boards -b seeed_xiao_s3_147`.

Call `esp_board_manager_init()` from `app_main()` and check its result. Use `esp_board_manager_init_device_by_name()` for a device marked `init_skip` after meeting its prerequisites. For a standalone peripheral marked `init_skip`, call `esp_board_periph_init()` before requesting its handle. When changing boards, make sure the project's SDK settings and build directory match the selected target.

In both component and `-c` modes, BMGR builds the selected board's `setup_device.c` into `gen_bmgr_codes` and adds the local components declared in `board_devices.yaml` as public dependencies. Applications can directly include `seeed_pcf8563.h`, `seeed_sht4x.h`, or `seeed_sy6974b.h` when the selected board uses the corresponding component under `components/`. No `PRIV_INCLUDE_DIRS` entry is needed in `main/CMakeLists.txt`.

## Board coverage

| Board ID | SoC | BMGR configuration | Native scope |
| --- | --- | --- | --- |
| `seeed_reterminal_e1001` | ESP32-S3 | Buttons, LED, buzzer, battery ADC and divider power, UART1, PDM mic, microSD, RTC, temperature/humidity and charger | UC8179 e-paper refresh. [Device](../devices/reterminal-e1001/AGENTS.md) |
| `seeed_reterminal_e1002` | ESP32-S3 | Buttons, LED, buzzer, battery ADC and divider power, UART1, PDM mic, microSD, RTC, temperature/humidity and charger | GDEP073E01 color e-paper refresh. [Device](../devices/reterminal-e1002/AGENTS.md) |
| `seeed_sensecap_indicator_gx` | ESP32-S3 | TCA9535, ST7701S RGB + 3-wire SPI LCD, I2C touch, backlight, user button, RP2040 reset and BMP rail | RP2040 communication and BMP3xx measurements. [Device](../devices/sensecap-indicator/AGENTS.md#display-assembly-provenance) |
| `seeed_sensecap_indicator_dx` | ESP32-S3 | TCA9535, DaXian RGB LCD, I2C touch, backlight, user button, RP2040 reset and BMP rail | RP2040 communication and BMP3xx measurements. [Device](../devices/sensecap-indicator/AGENTS.md#display-assembly-provenance) |
| `seeed_sensecap_watcher` | ESP32-S3 | PCA9535 and device rails, SPD2010 LCD and touch, backlight, analog battery input, knob rotation and press, WS2812, audio, microSD and RTC | SSCMA camera, battery/status application logic. [Device](../devices/sensecap-watcher/AGENTS.md) |
| `seeed_xiao_s3_147` | ESP32-S3 | Buttons, JD9853A LCD, backlight, PDM mic, touch I2C and interrupt | AXS5106L touch driver and microSD. [Device](../devices/xiao-s3-147/AGENTS.md) |

## Initialization details

- **E1001 and E1002 microSD.** Check the active-low card detect input and keep e-paper chip select high during card transactions. Enable the rail with `esp_board_device_power_ctrl("sdcard", true)`, wait 20 ms, then initialize `sdcard` at `/sdcard`. Close all files and deinitialize `sdcard` before switching its rail off with `esp_board_device_power_ctrl("sdcard", false)`. Release `sd_power` afterward. Use a single SPI2 bus owner when combining e-paper and microSD.
- **E1001, E1002 and XIAO microphones.** Initialize `microphone` on demand before opening the codec input. E1001 and E1002 use `mic_power` for the PDM rail. After closing and deinitializing the codec, switch the rail off with `esp_board_device_power_ctrl("microphone", false)` and release `mic_power`.
- **E1001 and E1002 battery and expansion UART.** Initialize `battery_adc_power` on demand and drive GPIO21 high. Wait at least 10 ms for the divider to settle before reading `adc_battery` on ADC1 channel 0, then drive GPIO21 low. Initialize `uart_expansion` when needed for UART1 TX on GPIO17 and RX on GPIO18. [Native battery BSP](../devices/reterminal-e1001/targets/bsp/src/bsp_battery.c)
- **Indicator display and touch.** Select GX or DX by panel assembly. Both use the BSP's 480 × 480 timings. GX sends the ST7701S register sequence, with chip select on expander IO4. DX uses direct RGB. The expander factory releases LCD reset and pulses touch reset on IO7 before touch probing. Initialize `lcd_backlight` and `lcd_touch` on demand. The default touch configuration probes FT6336U at 7-bit `0x48` or `0x38`. For a GT911 assembly, set `lcd_touch.chip` to `gt911`, `config.io_i2c_config.lcd_cmd_bits` to `16`, and the I2C reference's `i2c_addr` to `[0xBA, 0x28]` in a BMGR amend. The factory selects the driver from the responding address. The GX FT6336U path rotates coordinates about pixel 479 on both axes. [Native touch BSP](../devices/sensecap-indicator/targets/bsp/src/bsp_touch.c)
- **Indicator RP2040 and BMP power.** Both assemblies map TCA9535 IO0–15 to virtual GPIO64–79. IO8 starts high to release the RP2040. Initialize `rp2040_reset` on demand to control its active-low reset at virtual GPIO72. IO10 starts low. Initialize `bmp_power` on demand and drive virtual GPIO74 high for the BMP3xx rail.
- **Watcher system hold and display.** The PCA9535 factory drives IO10 high and waits at least 100 ms to hold battery power. BMGR maps IO0–15 to virtual GPIO64–79 and leaves the five device rails low at boot. IO7 (camera reset) remains an input. Before initializing `display_lcd` or `lcd_touch` from a powered-off state, call `esp_board_device_power_ctrl("lcd_touch", true)` and wait at least 100 ms for the shared rail. `lcd_touch` probes 7-bit `0x53` and polls the controller. Apply the BSP's wake-and-retry sequence if the first read needs it. Initialize `lcd_backlight` after the display. [Native touch BSP](../devices/sensecap-watcher/targets/bsp/src/bsp_touch.c)
- **Watcher rotation, press and RGB.** `knob` uses the BMGR GPIO quadrature driver on GPIO41/42. Register events with `esp_board_device_callback_register()` or read the `knob_handle` from `dev_knob_handles_t`. Register button events separately on `knob_button`, which polls the active-low IO3 of the PCA9535. `rgb_led` is one RMT-driven WS2812 on GPIO40 in GRB order. [Vendor LED setup](https://github.com/Seeed-Studio/SenseCAP-Watcher-Firmware/blob/main/components/sensecap-watcher/sensecap-watcher.c#L274-L291)
- **Watcher audio and microSD.** Initialize `audio_dac` or `audio_adc` on demand and use 16 kHz, 16-bit samples. With `esp_codec_dev` 2.0, open the DAC with `channel = 1`. Open the ADC with `channel = 2` and `channel_mask = 0x02` to select the right I2S slot. The default `audio_adc` is ES7243E at 7-bit `0x14`. For ES7243 at 7-bit `0x13`, amend the device's `chip` to `es7243` and its I2C reference's `address` to `0x26`. Check active-low expander IO4 before initializing `sdcard` at `/sdcard`. The mount configuration sets `format_if_mount_failed` to `false`. [Native audio BSP](../devices/sensecap-watcher/targets/bsp/src/bsp_audio.c) · [Native microSD BSP](../devices/sensecap-watcher/targets/bsp/src/bsp_sdcard.c)
- **Watcher battery and Grove.** Initialize `bat_adc_power` and drive virtual GPIO79 high before sampling `adc_battery` on ADC1 channel 2 (GPIO3) with 2.5 dB attenuation. The BSP's battery voltage in mV is the calibrated pin voltage multiplied by 82/20. Drive GPIO79 low when done. Initialize `grove_power` on demand to control virtual GPIO78.
- **XIAO display and touch wiring.** The `display_lcd` factory pulses GPIO13 once for the shared LCD/touch reset. The panel runs the stock ESP-IDF ST7789 initialization and then applies the board's JD9853A register table. Wait 120 ms after the panel turns on before initializing `lcd_backlight`. The touch driver can initialize `i2c_touch` on I2C0 (SDA5/SCL6) and `gpio_touch_int` on GPIO44 on demand. The USB Serial/JTAG console leaves GPIO43 and GPIO44 available to the board wiring. [Native display BSP](../devices/xiao-s3-147/targets/bsp/src/bsp_display.c)

### Watcher power devices

| Power device | Expander IO | Virtual GPIO | BMGR consumer |
| --- | --- | --- | --- |
| `sd_power` | 8 | 72 | `sdcard` |
| `lcd_power` | 9 | 73 | `display_lcd`, `lcd_touch` |
| `audio_power` | 12 | 76 | `audio_dac`, `audio_adc` |
| `grove_power` | 14 | 78 | Application |
| `bat_adc_power` | 15 | 79 | Application (`adc_battery`) |

All five rails are active high. BMGR powers a bound consumer during its initialization. To power a rail down after its last consumer has finished cleanup, call `esp_board_device_power_ctrl(consumer, false)` and release the power device if the call reinitialized it. Keep a shared rail on while either consumer is active. For standalone rails on Watcher, Indicator and reTerminal, initialize the named power device, then use `gpio_set_level()` from `driver/gpio.h` on the listed pin. Set the inactive level before releasing the power device. Watcher and Indicator enable `CONFIG_IO_EXPANDER_ENABLE_GPIO_API_WRAPPER` in the board defaults so the GPIO API routes virtual pins to the expander.

### I2C devices and public APIs

| BMGR device | 7-bit address and bus | Public header and operations |
| --- | --- | --- |
| `rtc_pcf8563` | `0x51` on `i2c_sensors` (E1001/E1002) or `i2c_board` (Watcher) | `seeed_pcf8563.h` · `seeed_pcf8563_get_time()`, `seeed_pcf8563_set_time()` using `struct tm` for 2000–2099 |
| `sensor_sht4x` | `0x44` on `i2c_sensors` (E1001/E1002) | `seeed_sht4x.h` · `seeed_sht4x_read()` returns °C and %RH after checking both CRC bytes |
| `charger_sy6974b` | `0x6B` on `i2c_charger` (E1001/E1002) | `seeed_sy6974b.h` · read charge status, input presence, current and faults, and set charging enable/current |

All three devices use `init_skip`. Initialize the named device explicitly, then use `esp_board_manager_get_device_handle()` and the matching public API. Each driver acquires a reference to the BMGR master bus on init, which initializes a deferred bus if needed. The driver removes its I2C device and releases the bus reference on deinit. Keep a single owner per I2C controller. On E1001/E1002, leave these devices deferred when using the native BSP on the same bus. On Watcher, BMGR already owns `i2c_board` for the expander. Finish all task-context driver calls before deinitializing the device.

Charger initialization attaches to the bus and probes the address. Call `seeed_sy6974b_apply_board_defaults()` explicitly to check the part ID, reset the chip, disable its watchdog and apply the BSP's 960 mA (1000 mA rounded down) and 4208 mV settings.

The package uses BMGR 0.7.6 with ESP-IDF 6.0 and is licensed under [Apache-2.0](LICENSE). The XIAO panel table retains the Seeed_GFX2 MIT notice in its source file.
