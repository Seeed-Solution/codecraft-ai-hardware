# reTerminal D1001

## Overview

ESP32-P4 touch display terminal with an onboard ESP32-C6, camera, audio, microSD and optional Mini-PCIe cellular expansion. The registered Target builds one button example. Other peripherals are documented and are not native interfaces.

## Profile

| Field | Value |
| --- | --- |
| ID | reterminal-d1001 |
| Format | 5 |
| Revision | unknown |
| Maintenance | unassigned |
| Maturity | experimental |

## Usage

Use `button_hello` as the supported development entry point. It logs GPIO 3 on the USB Serial/JTAG console. Display, touch, camera, audio, storage, wireless and cellular behavior stay in the notes below until a native interface exists.

## Physical layout

unknown; revision-specific orientation and imagery have not been verified.

## Hardware notes

Seeed's getting-started guide identifies the controller as ESP32-P4NRW32 with 32MB PSRAM and a 400MHz dual-core RISC-V processor. Wireless communication uses an onboard ESP32-C6 supporting Wi-Fi 6 (2.4GHz), Bluetooth 5 (LE), and 802.15.4. Storage is 32MB QSPI Flash, support Micro SD card. The specification table lists Mini-PCIe for 4G (optional) and On-board antenna and external Antenna.

The display is an 8-inch 800×1280 MIPI-DSI panel, driver IC 9365DA-H3, luminance 250, touch IC GSL3670. The camera sensor SC2356 on MIPI-CSI, with an active array of 1608×1208. Audio lists a dual microphone, speaker 2W@8Ω NS4150B, codec ES8311, and audio ADC ES7210. Power input is USB Type-C 5V, with a 2500mAh battery. Other parts are RTC PCF8563T and motion sensor LSM6DS3TR.

Seeed's factory firmware defaults select USB Serial/JTAG as the console and QIO flash mode. Those defaults also set CONFIG_ESPTOOLPY_FLASHSIZE_16MB, CONFIG_SPIRAM and CONFIG_SPIRAM_SPEED_200M. The V1.0 schematic names flash device U17 value W25Q256JVEIQ. The published factory image reTerminal_D1001_esp32p4_factory_firmware_2025_12_17_01.bin has image headers at file offsets 0x2000 and 0x10000. Both headers are magic 0xE9, chip id 0x0012, spi_mode 2 and spi_size nibble 4. ESP-IDF 6.0.2 defines spi_mode 2 as DIO and spi_size 4 as 16 MB, and writes a DIO header even when QIO is selected: esptool flashes the bootloader in DIO, then the bootloader switches to quad mode. Those headers carry min_chip_rev_full 1 and max_chip_rev_full 199.

Seeed's speaker guide assigns shared I2C to GPIO 20 and GPIO 21, speaker I2S clocks and data to GPIO 33, GPIO 32, GPIO 31 and GPIO 30, and sets the power-amplifier enable high on PCA9535 P13, which it also names EXP_GPO11. It lists codec I2C address 0x18 and PCA9535 I2C address 0x20. That guide's speaker example defines I2S data-in as GPIO 11. The microphone guide assigns the ES7210 I2S pins to GPIO 29, GPIO 28, GPIO 27 and GPIO 26, and lists ES7210 I2C address 0x40.

The official BSP header names button input GPIO 3. Factory initialization sets that input to active level 1 and disables the internal pull, and registers a 3000 ms long-press callback. At commit 5074d3b2 the single-click callback turns the display brightness to 0 and the panel off, or restores both. The 3000 ms callback logs system power off, sets expander LTE power to 0, then sets BSP_PWR_HOLD to 0. BSP_PWR_HOLD is expander bit 8, and setting it to 1 turns on vdd_3v3. The getting-started guide says a long press of the green button for more than 3 seconds powers the unit on, and a short press turns the screen off or wakes it. This header defines one button, and those two callbacks implement that button.

The BSP header and the factory sdkconfig assign the ESP32-C6 SDIO pins CLK GPIO 11, CMD GPIO 6, D0 GPIO 7, D1 GPIO 8, D2 GPIO 9, D3 GPIO 10, and reset GPIO 13 (`CONFIG_ESP_HOSTED_SDIO_GPIO_RESET_SLAVE`). The same header sets speaker I2S data-in BSP_DAC_I2S_SDIN to GPIO_NUM_NC. The header also names C6 UART and boot pins, the LCD backlight, touch interrupt, touch/camera I2C, microSD pins, RGB LED pins, RTC and IMU interrupts, LTE wake host GPIO 2, battery read GPIO 18, battery charge state GPIO 15, VSYS power-good GPIO 4 and USB insert detect GPIO 17. Factory init treats the microSD socket as inserted when the level is 0. Committed bsp_rgb_led_duty_set uses duty_cycle = (1024 * (100 - percent)) / 100, so percent 0 is duty 1024 and percent 100 is duty 0. bsp_led_red_set, bsp_led_green_set and bsp_led_blue_set pass percent 0 to turn the LED off. LED active level 0. Expander bits in that header are bit 11 power-amplifier enable, bit 8 power hold, bit 0 LCD power, bit 7 backlight enable, bit 2 LCD reset, bit 12 touch reset, bit 3 camera power-down, bit 1 camera enable, bit 9 camera reset, bit 10 charge enable, bit 6 battery-read enable, bit 13 LTE airplane mode, bit 14 LTE reset, bit 15 LTE power, and bit 4 LTE DTR. The charge-enable write is 0, and the comment says 1 disables battery charge and 0 enables it. The same header defines LoRa pins on GPIO 5 and GPIO 49 through GPIO 54. No other file at commit 5074d3b2 references BSP_LORA. The getting-started specification table does not list LoRa.

ESP-IDF 6.0.2 defaults the minimum supported ESP32-P4 revision to v3.1 when revisions below v3.0 are not selected, and the maximum to v3.99. Its default CPU frequency for that selection is 400 MHz. Seeed's I2S examples set CONFIG_ESP32P4_SELECTS_REV_LESS_V3 and CONFIG_ESP32P4_REV_MIN_1. The getting-started guide does not state the silicon revision of shipping units.

An ESP-IDF 6.0.2 build of `button_hello` with this configuration produced a bootloader of 0x6180 bytes. The default partition-table offset 0x8000 leaves 0x6000 bytes after the image base 0x2000. ESP-IDF allows `PARTITION_TABLE_OFFSET` to move, in multiples of 0x1000, when the bootloader needs more room. This Target sets it to 0x9000. Seeed's factory `partitions.csv` still starts nvs at 0x9000, which assumes the default table offset.

Pin macros used by this Target are in [bsp_pins.h][bsp-pins].

## Implementation references

The [esp-idf/reterminal-d1001 Target][readme] provides the native reference implementation. Keep hardware behavior here; the Target owns executable code and build configuration.

### button_hello

`bsp_button.h` reads GPIO 3, active level 1, with the internal pull disabled. `button_hello` logs `button pressed` and `button released` on the USB Serial/JTAG console. Display, touch, camera, audio, microSD, the ESP32-C6 and Mini-PCIe are not implemented.

## Specifications

### Controller

| Fact | Type | Value | Unit | Status | Source | Assertion / reason |
| --- | --- | --- | --- | --- | --- | --- |
| Controller (`mcu`) | string | ESP32-P4NRW32 | — | documented | [device-notes][device-notes] | controller as {value} |
| CPU frequency (`cpu_mhz`) | integer | 400 | MHz | documented | [device-notes][device-notes] | {value}MHz dual-core |
| Flash capacity (`flash`) | integer | 32 | MB | documented | [device-notes][device-notes] | {value}MB QSPI Flash |
| PSRAM capacity (`psram`) | integer | 32 | MB | documented | [device-notes][device-notes] | with {value}MB PSRAM |

### Connectivity

| Fact | Type | Value | Unit | Status | Source | Assertion / reason |
| --- | --- | --- | --- | --- | --- | --- |
| Antenna (`antenna`) | string | On-board antenna and external Antenna | — | documented | [device-notes][device-notes] | {value} |
| Bluetooth (`bluetooth`) | string | Bluetooth 5 (LE) | — | documented | [device-notes][device-notes] | {value}, and 802.15.4 |
| C6 boot (`c6_boot`) | integer | 12 | GPIO | documented | [bsp-pins][bsp-pins] | C6 boot GPIO {value} |
| C6 RXD0 (`c6_rxd0`) | integer | 47 | GPIO | documented | [bsp-pins][bsp-pins] | C6 RXD0 GPIO {value} |
| C6 TXD0 (`c6_txd0`) | integer | 48 | GPIO | documented | [bsp-pins][bsp-pins] | C6 TXD0 GPIO {value} |
| Cellular expansion (`cellular`) | string | Mini-PCIe for 4G (optional) | — | documented | [device-notes][device-notes] | {value} |
| Console (`console`) | string | USB Serial/JTAG | — | documented | [device-notes][device-notes] | {value} as the console |
| Flash mode (`flash_mode`) | string | QIO | — | documented | [device-notes][device-notes] | {value} flash mode |
| IEEE 802.15.4 (`ieee802154`) | string | 802.15.4 | — | documented | [device-notes][device-notes] | and {value}. |
| MicroSD CLK (`sd_clk`) | integer | 43 | GPIO | documented | [bsp-pins][bsp-pins] | microSD CLK GPIO {value} |
| MicroSD CMD (`sd_cmd`) | integer | 44 | GPIO | documented | [bsp-pins][bsp-pins] | microSD CMD GPIO {value} |
| MicroSD D0 (`sd_d0`) | integer | 39 | GPIO | documented | [bsp-pins][bsp-pins] | microSD D0 GPIO {value} |
| MicroSD D1 (`sd_d1`) | integer | 40 | GPIO | documented | [bsp-pins][bsp-pins] | microSD D1 GPIO {value} |
| MicroSD D2 (`sd_d2`) | integer | 41 | GPIO | documented | [bsp-pins][bsp-pins] | microSD D2 GPIO {value} |
| MicroSD D3 (`sd_d3`) | integer | 42 | GPIO | documented | [bsp-pins][bsp-pins] | microSD D3 GPIO {value} |
| MicroSD detect (`sd_detect`) | integer | 45 | GPIO | documented | [bsp-pins][bsp-pins] | microSD detect GPIO {value} |
| MicroSD inserted level (`sd_inserted_level`) | integer | 0 | level | documented | [device-notes][device-notes] | inserted when the level is {value} |
| MicroSD power (`sd_power`) | integer | 46 | GPIO | documented | [bsp-pins][bsp-pins] | microSD power GPIO {value} |
| SDIO CLK (`sdio_clk`) | integer | 11 | GPIO | documented | [bsp-pins][bsp-pins] | SDIO CLK GPIO {value} |
| SDIO CMD (`sdio_cmd`) | integer | 6 | GPIO | documented | [bsp-pins][bsp-pins] | SDIO CMD GPIO {value} |
| SDIO D0 (`sdio_d0`) | integer | 7 | GPIO | documented | [bsp-pins][bsp-pins] | SDIO D0 GPIO {value} |
| SDIO D1 (`sdio_d1`) | integer | 8 | GPIO | documented | [bsp-pins][bsp-pins] | SDIO D1 GPIO {value} |
| SDIO D2 (`sdio_d2`) | integer | 9 | GPIO | documented | [bsp-pins][bsp-pins] | SDIO D2 GPIO {value} |
| SDIO D3 (`sdio_d3`) | integer | 10 | GPIO | documented | [bsp-pins][bsp-pins] | SDIO D3 GPIO {value} |
| SDIO reset (`sdio_reset`) | integer | 13 | GPIO | documented | [bsp-pins][bsp-pins] | SDIO reset GPIO {value} |
| Storage (`storage`) | string | Micro SD card | — | documented | [device-notes][device-notes] | support {value} |
| Wi-Fi (`wifi`) | string | Wi-Fi 6 (2.4GHz) | — | documented | [device-notes][device-notes] | {value}, Bluetooth |
| Wireless SoC (`wireless_soc`) | string | ESP32-C6 | — | documented | [device-notes][device-notes] | onboard {value} |

### Inputs

| Fact | Type | Value | Unit | Status | Source | Assertion / reason |
| --- | --- | --- | --- | --- | --- | --- |
| Battery charge state (`bat_charge_state`) | integer | 15 | GPIO | documented | [bsp-pins][bsp-pins] | battery charge state GPIO {value} |
| Battery read (`bat_read`) | integer | 18 | GPIO | documented | [bsp-pins][bsp-pins] | battery read GPIO {value} |
| Button GPIO (`button_gpio`) | integer | 3 | GPIO | documented | [bsp-pins][bsp-pins] | button input GPIO {value} |
| Button active level (`button_active_level`) | integer | 1 | level | documented | [bsp-button-c][bsp-button-c] | active level {value} |
| Camera active array (`camera_array`) | string | 1608×1208 | — | documented | [device-notes][device-notes] | active array of {value} |
| Camera bus (`camera_bus`) | string | MIPI-CSI | — | documented | [device-notes][device-notes] | on {value}, |
| Camera sensor (`camera`) | string | SC2356 | — | documented | [device-notes][device-notes] | camera sensor {value} |
| ES7210 I2C address (`es7210_address`) | string | 0x40 | — | documented | [device-notes][device-notes] | ES7210 I2C address {value} |
| IMU interrupt (`imu_int`) | integer | 19 | GPIO | documented | [bsp-pins][bsp-pins] | IMU interrupt GPIO {value} |
| Microphone (`microphone`) | string | dual microphone | — | documented | [device-notes][device-notes] | a {value}, |
| Microphone LRCK (`mic_lrck`) | integer | 27 | GPIO | documented | [bsp-pins][bsp-pins] | microphone LRCK GPIO {value} |
| Microphone MCLK (`mic_mclk`) | integer | 29 | GPIO | documented | [bsp-pins][bsp-pins] | microphone MCLK GPIO {value} |
| Microphone SCLK (`mic_sclk`) | integer | 28 | GPIO | documented | [bsp-pins][bsp-pins] | microphone SCLK GPIO {value} |
| Microphone SDOUT (`mic_sdout`) | integer | 26 | GPIO | documented | [bsp-pins][bsp-pins] | microphone SDOUT GPIO {value} |
| Motion sensor (`imu`) | string | LSM6DS3TR | — | documented | [device-notes][device-notes] | motion sensor {value} |
| Touch IC (`touch`) | string | GSL3670 | — | documented | [device-notes][device-notes] | touch IC {value} |
| Touch and camera I2C SCL (`cam_i2c_scl`) | integer | 38 | GPIO | documented | [bsp-pins][bsp-pins] | touch and camera I2C SCL GPIO {value} |
| Touch and camera I2C SDA (`cam_i2c_sda`) | integer | 37 | GPIO | documented | [bsp-pins][bsp-pins] | touch and camera I2C SDA GPIO {value} |
| Touch interrupt (`touch_int`) | integer | 16 | GPIO | documented | [bsp-pins][bsp-pins] | touch interrupt GPIO {value} |
| USB insert detect (`usb_insert`) | integer | 17 | GPIO | documented | [bsp-pins][bsp-pins] | USB insert detect GPIO {value} |
| VSYS power-good (`vsys_pg`) | integer | 4 | GPIO | documented | [bsp-pins][bsp-pins] | VSYS power-good GPIO {value} |

### Outputs

| Fact | Type | Value | Unit | Status | Source | Assertion / reason |
| --- | --- | --- | --- | --- | --- | --- |
| Audio ADC (`audio_adc`) | string | ES7210 | — | documented | [device-notes][device-notes] | audio ADC {value} |
| Blue LED (`led_b`) | integer | 23 | GPIO | documented | [bsp-pins][bsp-pins] | blue LED GPIO {value} |
| Codec (`codec`) | string | ES8311 | — | documented | [device-notes][device-notes] | codec {value} |
| Codec I2C address (`es8311_address`) | string | 0x18 | — | documented | [device-notes][device-notes] | codec I2C address {value} |
| Display bus (`display_bus`) | string | MIPI-DSI | — | documented | [device-notes][device-notes] | {value} panel |
| Display driver (`display`) | string | 9365DA-H3 | — | documented | [device-notes][device-notes] | driver IC {value} |
| Display height (`display_height`) | integer | 1280 | px | documented | [device-notes][device-notes] | 800×{value} |
| Display width (`display_width`) | integer | 800 | px | documented | [device-notes][device-notes] | {value}×1280 |
| Green LED (`led_g`) | integer | 36 | GPIO | documented | [bsp-pins][bsp-pins] | green LED GPIO {value} |
| I2C SCL (`i2c_scl`) | integer | 21 | GPIO | documented | [bsp-pins][bsp-pins] | I2C SCL GPIO {value} |
| I2C SDA (`i2c_sda`) | integer | 20 | GPIO | documented | [bsp-pins][bsp-pins] | I2C SDA GPIO {value} |
| LCD backlight (`lcd_backlight`) | integer | 14 | GPIO | documented | [bsp-pins][bsp-pins] | LCD backlight GPIO {value} |
| LED active level (`led_active_level`) | integer | 0 | level | documented | [device-notes][device-notes] | LED active level {value} |
| Luminance (`luminance`) | integer | 250 | cd/m2 | documented | [device-notes][device-notes] | luminance {value} |
| PCA9535 I2C address (`pca9535_address`) | string | 0x20 | — | documented | [device-notes][device-notes] | PCA9535 I2C address {value} |
| Panel size (`panel_size`) | integer | 8 | inch | documented | [device-notes][device-notes] | an {value}-inch |
| Power amplifier (`amplifier`) | string | NS4150B | — | documented | [device-notes][device-notes] | Ω {value}, |
| Power amplifier enable (`pa_enable`) | string | PCA9535 P13 | — | documented | [device-notes][device-notes] | enable high on {value} |
| Red LED (`led_r`) | integer | 22 | GPIO | documented | [bsp-pins][bsp-pins] | red LED GPIO {value} |
| Speaker I2S BCK (`spk_bck`) | integer | 32 | GPIO | documented | [bsp-pins][bsp-pins] | speaker I2S BCK GPIO {value} |
| Speaker I2S DO (`spk_do`) | integer | 30 | GPIO | documented | [bsp-pins][bsp-pins] | speaker I2S DO GPIO {value} |
| Speaker I2S MCK (`spk_mck`) | integer | 33 | GPIO | documented | [bsp-pins][bsp-pins] | speaker I2S MCK GPIO {value} |
| Speaker I2S WS (`spk_ws`) | integer | 31 | GPIO | documented | [bsp-pins][bsp-pins] | speaker I2S WS GPIO {value} |
| Speaker impedance (`speaker_impedance`) | integer | 8 | ohm | documented | [device-notes][device-notes] | 2W@{value}Ω |
| Speaker power (`speaker_power`) | integer | 2 | W | documented | [device-notes][device-notes] | {value}W@8Ω |

### Power

| Fact | Type | Value | Unit | Status | Source | Assertion / reason |
| --- | --- | --- | --- | --- | --- | --- |
| Battery (`battery`) | integer | 2500 | mAh | documented | [device-notes][device-notes] | {value}mAh |
| LTE wake (`lte_wake`) | integer | 2 | GPIO | documented | [bsp-pins][bsp-pins] | LTE wake host GPIO {value} |
| Power input (`power_input`) | string | USB Type-C 5V | — | documented | [device-notes][device-notes] | {value}, with |
| RTC (`rtc`) | string | PCF8563T | — | documented | [device-notes][device-notes] | RTC {value} |
| RTC interrupt (`rtc_int`) | integer | 34 | GPIO | documented | [bsp-pins][bsp-pins] | RTC interrupt GPIO {value} |

### Accessories

| Fact | Type | Value | Unit | Status | Source | Assertion / reason |
| --- | --- | --- | --- | --- | --- | --- |
| Accessories (`accessories`) | string | — | — | unknown | — | No accessory list is given by the getting-started specification table. |

## Limitations

- Physical board revision and on-device verification are not recorded.
- GPIO 3 is the only button in the committed factory BSP. A single click blanks or wakes the display, and the 3000 ms hold releases expander bit 8 to power off. The getting-started guide describes those actions as the green button. Its long press while the unit is off is the power-on path, which this firmware callback does not implement.
- Shipping ESP32-P4 silicon revision is not stated. This Target follows ESP-IDF 6.0.2's default window, v3.1 through v3.99. The published factory image accepts revisions 1 through 199. Seeed's I2S examples select revisions below v3.0. A unit at exactly v3.0 is outside this Target's window.
- Display, touch, camera, audio, RTC, IMU, microSD, the ESP32-C6 and the optional Mini-PCIe slot are documented and are not registered native interfaces.
- GPIO 11 is the factory SDIO clock. The committed BSP sets speaker I2S data-in to GPIO_NUM_NC. The speaker example still assigns GPIO 11 to I2S data-in. This Target uses the SDIO assignment and does not connect speaker I2S data-in.
- The upstream header defines LoRa pins. No other file at that commit references them, and the getting-started specification table does not list LoRa, so LoRa is not a recorded product function.
- Expander-controlled LCD, camera, battery and LTE signals are named in the notes and are not implemented.
- The ESP-IDF 6.0.2 bootloader for this configuration does not fit the default partition-table offset. The table is at 0x9000. Seeed's factory CSV is not reused.

## Source conflicts

| Source | Resolution |
| --- | --- |
| [device-notes][device-notes] | Installed flash capacity follows the getting-started guide's 32MB QSPI Flash. The factory sdkconfig.defaults and the published image header both describe 16 MB. Schematic U17 is W25Q256JVEIQ; this repository does not convert that part number into a capacity. The Target flash-size setting is 32 MB. |
| [device-notes][device-notes] | GPIO 11 follows the BSP header and factory sdkconfig SDIO clock. The committed header sets speaker I2S data-in to GPIO_NUM_NC. The speaker example's I2S data-in on GPIO 11 is not used. |
| [device-notes][device-notes] | Chip revision follows the ESP-IDF 6.0.2 default, minimum v3.1, by setting CONFIG_ESP32P4_REV_MIN_301. Seeed's factory defaults do not select a revision. Seeed's I2S examples and the published image select the pre-v3 window. The shipping revision remains unknown. |
| [device-notes][device-notes] | The partition table offset is 0x9000 so the ESP-IDF 6.0.2 bootloader of 0x6180 bytes fits. Seeed's factory CSV keeps nvs at 0x9000 and is not reused. |

## Physical acceptance

### Preconditions

Identify the unit, its ESP32-P4 revision, the USB Serial/JTAG port and the authorized write scope. Run `button_hello` only. A build is not a physical pass.

### identity

- Interfaces: none
- Source: [target][target]

Record board identity, the chip revision reported by the ROM, the connected port and the approved write scope.

Expected: identity is unambiguous. The shipping revision is unknown in this document, so record the observed revision rather than matching a stored value.

### recovery

- Interfaces: none
- Source: [target][target]

After the button case, power-cycle with the guide's green-button procedure and confirm the console returns.

Expected: the console is available again after power-up. Record any failure to recover.

### button

- Interfaces: input
- Source: [bsp-button][bsp-button]

Run `button_hello`. Drive GPIO 3 high, then return it low. The committed factory BSP uses this input for the green button.

Expected: the console contains `button pressed` while GPIO 3 is high and `button released` when it returns low.

## Sources

- [device-notes][device-notes]
- [bsp-pins][bsp-pins]
- [bsp-button][bsp-button]
- [bsp-button-c][bsp-button-c]
- [readme][readme]
- [target][target]
- [wiki][wiki]
- [speaker][speaker]
- [microphone][microphone]
- [schematic][schematic]
- [upstream][upstream]
- [factory-sdkconfig][factory-sdkconfig]
- [factory-image][factory-image]
- [idf-rev][idf-rev]
- [idf-image][idf-image]

[device-notes]: AGENTS.md#hardware-notes
[bsp-pins]: targets/bsp/include/bsp_pins.h
[bsp-button]: targets/bsp/include/bsp_button.h
[bsp-button-c]: targets/bsp/src/bsp_button.c
[readme]: targets/README.md
[target]: targets/target.json
[wiki]: https://wiki.seeedstudio.com/getting_started_with_reterminal_d1001/
[speaker]: https://wiki.seeedstudio.com/driving_reterminal_d1001_speaker/
[microphone]: https://wiki.seeedstudio.com/driving_reterminal_d1001_microphone/
[schematic]: https://files.seeedstudio.com/wiki/reTerminal_d10xx/res/reTerminal_D1001_260715.pdf
[upstream]: https://github.com/Seeed-Studio/reTerminal-D1001/tree/5074d3b2f45626b261298e305aaf792036febc5a
[factory-sdkconfig]: https://github.com/Seeed-Studio/reTerminal-D1001/blob/5074d3b2f45626b261298e305aaf792036febc5a/examples/factory_firmware/sdkconfig.defaults
[factory-image]: https://github.com/Seeed-Studio/reTerminal-D1001/blob/5074d3b2f45626b261298e305aaf792036febc5a/firmware/reTerminal_D1001_esp32p4_factory_firmware_2025_12_17_01.bin
[idf-rev]: https://github.com/espressif/esp-idf/blob/v6.0.2/components/esp_hw_support/port/esp32p4/Kconfig.hw_support
[idf-image]: https://github.com/espressif/esp-idf/blob/v6.0.2/components/bootloader_support/include/esp_app_format.h
