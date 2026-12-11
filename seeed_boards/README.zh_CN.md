# Seeed 开发板 ESP Board Manager 板包

[English](README.md)

本板包提供 6 份 ESP32-S3 的 ESP Board Manager（BMGR）板级配置，其中 SenseCAP Indicator 的 GX 和 DX 面板各用一个板名。硬件、厂商来源和原生示例见[设备文档](../devices/AGENTS.md)。

## 在 ESP-IDF 工程中使用

在应用的 `main/idf_component.yml` 中添加以下依赖。

```yaml
dependencies:
  espressif/esp_board_manager: "^0.7.6"
  seeed_boards:
    path: /path/to/seeed_boards
```

在应用目录中激活 ESP-IDF 6.0，先配置一次工程以下载 BMGR。请替换为所需的板名。

```bash
source /path/to/esp-idf/export.sh
IDF_TARGET=esp32s3 idf.py reconfigure
export IDF_EXTRA_ACTIONS_PATH="$PWD/managed_components/espressif__esp_board_manager"
idf.py bmgr -b seeed_xiao_s3_147
idf.py build
```

若要直接从本地源码目录使用板包，请在 `main/idf_component.yml` 中只保留 BMGR 依赖，再用 `idf.py bmgr -c /path/to/seeed_boards/boards -b seeed_xiao_s3_147` 选择板卡。

在 `app_main()` 中调用 `esp_board_manager_init()` 并检查返回值。标记 `init_skip` 的设备需要先满足相应条件，再调用 `esp_board_manager_init_device_by_name()`。单独使用标记 `init_skip` 的外设时，先调用 `esp_board_periph_init()`，再取得句柄。切换板卡时，确认工程的 SDK 配置及构建目录对应所选芯片。

组件模式和 `-c` 模式下，BMGR 都会将所选板卡的 `setup_device.c` 编入 `gen_bmgr_codes`，并将 `board_devices.yaml` 声明的本地组件设为公开依赖。如果所选板卡使用 `components/` 下对应的组件，应用就可以直接包含 `seeed_pcf8563.h`、`seeed_sht4x.h` 或 `seeed_sy6974b.h`。`main/CMakeLists.txt` 无需添加 `PRIV_INCLUDE_DIRS`。

## 板卡覆盖

| 板名 | 芯片 | BMGR 配置 | 原生实现范围 |
| --- | --- | --- | --- |
| `seeed_reterminal_e1001` | ESP32-S3 | 按键、状态灯、蜂鸣器、电池 ADC 及分压供电、UART1、PDM 麦克风、microSD、RTC、温湿度传感器和充电芯片 | UC8179 墨水屏刷新。[设备文档](../devices/reterminal-e1001/AGENTS.md) |
| `seeed_reterminal_e1002` | ESP32-S3 | 按键、状态灯、蜂鸣器、电池 ADC 及分压供电、UART1、PDM 麦克风、microSD、RTC、温湿度传感器和充电芯片 | GDEP073E01 彩色墨水屏刷新。[设备文档](../devices/reterminal-e1002/AGENTS.md) |
| `seeed_sensecap_indicator_gx` | ESP32-S3 | TCA9535、ST7701S RGB + 3 线 SPI 屏、I2C 触摸、背光、按键、RP2040 复位及 BMP 供电 | RP2040 通信和 BMP3xx 测量。[设备文档](../devices/sensecap-indicator/AGENTS.md#display-assembly-provenance) |
| `seeed_sensecap_indicator_dx` | ESP32-S3 | TCA9535、DaXian RGB 屏、I2C 触摸、背光、按键、RP2040 复位及 BMP 供电 | RP2040 通信和 BMP3xx 测量。[设备文档](../devices/sensecap-indicator/AGENTS.md#display-assembly-provenance) |
| `seeed_sensecap_watcher` | ESP32-S3 | PCA9535 及各路供电、SPD2010 屏与触摸、背光、电池 ADC、旋钮转动和按压、WS2812、音频、microSD 和 RTC | SSCMA 摄像头、电池电压和状态的应用逻辑。[设备文档](../devices/sensecap-watcher/AGENTS.md) |
| `seeed_xiao_s3_147` | ESP32-S3 | 按键、JD9853A LCD、背光、PDM 麦克风、触摸 I2C 和中断脚 | AXS5106L 触摸驱动及 microSD。[设备文档](../devices/xiao-s3-147/AGENTS.md) |

## 初始化顺序

- **E1001 和 E1002 的 microSD。** 检查低电平有效的插卡检测脚，读写卡时保持墨水屏片选为高电平。通过 `esp_board_device_power_ctrl("sdcard", true)` 上电，等待 20 ms，再初始化 `sdcard` 并挂载到 `/sdcard`。关闭所有文件并反初始化 `sdcard` 后，通过 `esp_board_device_power_ctrl("sdcard", false)` 断电，再释放 `sd_power`。同时使用墨水屏和 microSD 时，由同一方管理 SPI2 总线。
- **E1001、E1002 和 XIAO 的麦克风。** 开启编解码器输入前，按需初始化 `microphone`。E1001 和 E1002 通过 `mic_power` 控制 PDM 供电。关闭及反初始化编解码器后，调用 `esp_board_device_power_ctrl("microphone", false)` 断电，再释放 `mic_power`。
- **E1001 和 E1002 的电池测量与扩展串口。** 按需初始化 `battery_adc_power`，将 GPIO21 拉高并等待分压电路稳定至少 10 ms，再从 ADC1 通道 0 的 `adc_battery` 读取。测完将 GPIO21 拉低。`uart_expansion` 按需初始化，对应 UART1 的 TX GPIO17 和 RX GPIO18。[原生电池 BSP](../devices/reterminal-e1001/targets/bsp/src/bsp_battery.c)
- **Indicator 的显示和触摸。** 按实际面板选择 GX 或 DX，两种面板都采用 BSP 的 480 × 480 时序。GX 通过扩展器 IO4 片选发送 ST7701S 初始化命令，DX 直接使用 RGB。扩展器工厂释放 LCD 复位，并通过 IO7 完成触摸复位后再探测。按需初始化 `lcd_backlight` 和 `lcd_touch`。默认按 7 位地址 `0x48`、`0x38` 探测 FT6336U。若实物搭载 GT911，通过 BMGR amend 将 `lcd_touch` 的 `chip` 改为 `gt911`、`config.io_i2c_config.lcd_cmd_bits` 改为 `16`、I2C 引用的 `i2c_addr` 改为 `[0xBA, 0x28]`。触摸工厂按应答地址选驱动。GX 的 FT6336U 路径以像素 479 为基准翻转两个坐标轴。[原生触摸 BSP](../devices/sensecap-indicator/targets/bsp/src/bsp_touch.c)
- **Indicator 的 RP2040 复位和 BMP 供电。** 两种面板的 TCA9535 都将 IO0–15 映射到虚拟 GPIO64–79。IO8 初始为高，释放 RP2040 复位。按需初始化 `rp2040_reset`，用虚拟 GPIO72 控制低电平有效的复位脚。IO10 初始为低。按需初始化 `bmp_power`，拉高虚拟 GPIO74 为 BMP3xx 供电。
- **Watcher 的系统保持和显示。** PCA9535 工厂拉高 IO10 并等待至少 100 ms，保持电池供电。BMGR 将 IO0–15 映射到虚拟 GPIO64–79，五路设备供电初始为低。IO7（摄像头复位）保持为输入。共用电源处于关闭状态时，先调用 `esp_board_device_power_ctrl("lcd_touch", true)` 上电并等待至少 100 ms，再初始化 `display_lcd` 或 `lcd_touch`。`lcd_touch` 探测 7 位地址 `0x53` 并轮询控制器。首次读取若需要唤醒，按 BSP 的顺序唤醒并重试。显示初始化后再初始化 `lcd_backlight`。[原生触摸 BSP](../devices/sensecap-watcher/targets/bsp/src/bsp_touch.c)
- **Watcher 的旋钮和 RGB 灯。** `knob` 使用 BMGR GPIO 正交编码器驱动，A/B 相对应 GPIO41/42。可通过 `esp_board_device_callback_register()` 注册事件，也可以通过 `dev_knob_handles_t` 取得 `knob_handle`。按压事件单独注册到 `knob_button`，它轮询 PCA9535 上低电平有效的 IO3。`rgb_led` 是 GPIO40 上的一颗 WS2812，通过 RMT 驱动，颜色分量顺序为 GRB。[厂商 LED 初始化](https://github.com/Seeed-Studio/SenseCAP-Watcher-Firmware/blob/main/components/sensecap-watcher/sensecap-watcher.c#L274-L291)
- **Watcher 的音频和 microSD。** 按需初始化 `audio_dac` 或 `audio_adc`，使用 16 kHz、16 位采样。在 `esp_codec_dev` 2.0 中，打开 DAC 时设 `channel = 1`，打开 ADC 时设 `channel = 2` 和 `channel_mask = 0x02` 以选中 I2S 右时隙。默认的 `audio_adc` 是 ES7243E，7 位地址为 `0x14`。若使用 ES7243（7 位地址 `0x13`），通过 amend 把设备的 `chip` 改为 `es7243`、I2C 引用的 `address` 改为 `0x26`。初始化 `sdcard` 并挂载到 `/sdcard` 前，检查低电平有效的扩展器 IO4 插卡信号。挂载配置的 `format_if_mount_failed` 为 `false`。[原生音频 BSP](../devices/sensecap-watcher/targets/bsp/src/bsp_audio.c) · [原生 microSD BSP](../devices/sensecap-watcher/targets/bsp/src/bsp_sdcard.c)
- **Watcher 的电池测量和 Grove。** 初始化 `bat_adc_power` 并拉高虚拟 GPIO79，再用 `adc_battery` 采样 GPIO3（ADC1 通道 2，衰减 2.5 dB）。BSP 的电池电压是管脚校准电压乘以 82/20，单位为 mV。测完将虚拟 GPIO79 拉低。按需初始化 `grove_power`，通过虚拟 GPIO78 控制 Grove 供电。
- **XIAO 的显示和触摸接线。** `display_lcd` 工厂通过 GPIO13 对 LCD 和触摸执行一次共用复位。面板先运行 ESP-IDF 自带的 ST7789 初始化，再应用板载 JD9853A 寄存器表。点亮面板后等待 120 ms，再初始化 `lcd_backlight`。触摸驱动可按需使用 I2C0（SDA5/SCL6）的 `i2c_touch` 和 GPIO44 的 `gpio_touch_int`。USB Serial/JTAG 控制台为板载接线留出 GPIO43 和 GPIO44。[原生显示 BSP](../devices/xiao-s3-147/targets/bsp/src/bsp_display.c)

### Watcher 供电设备

| 供电设备 | 扩展器 IO | 虚拟 GPIO | BMGR 用电设备 |
| --- | --- | --- | --- |
| `sd_power` | 8 | 72 | `sdcard` |
| `lcd_power` | 9 | 73 | `display_lcd`、`lcd_touch` |
| `audio_power` | 12 | 76 | `audio_dac`、`audio_adc` |
| `grove_power` | 14 | 78 | 应用 |
| `bat_adc_power` | 15 | 79 | 应用（`adc_battery`） |

五路供电均为高电平有效。BMGR 在初始化已绑定的用电设备时上电。最后一个用电设备完成清理后，调用 `esp_board_device_power_ctrl(用电设备名, false)` 断电。如果该调用重新初始化了供电设备，再释放它。共用电源需要保持开启，直到两个用电设备都停止使用。对于 Watcher、Indicator 和 reTerminal 的独立供电，先初始化供电设备，再通过 `driver/gpio.h` 的 `gpio_set_level()` 控制对应引脚。释放供电设备前先断电。Watcher 和 Indicator 的板级默认配置启用了 `CONFIG_IO_EXPANDER_ENABLE_GPIO_API_WRAPPER`，GPIO API 会把虚拟引脚操作转给扩展器。

### I2C 设备和公开 API

| BMGR 设备名 | 7 位地址和总线 | 公开头文件和操作 |
| --- | --- | --- |
| `rtc_pcf8563` | `0x51`，E1001/E1002 使用 `i2c_sensors`，Watcher 使用 `i2c_board` | `seeed_pcf8563.h` · `seeed_pcf8563_get_time()`、`seeed_pcf8563_set_time()` 用 `struct tm` 读写 2000–2099 年的时间 |
| `sensor_sht4x` | `0x44`，E1001/E1002 的 `i2c_sensors` | `seeed_sht4x.h` · `seeed_sht4x_read()` 校验两个 CRC 字节，返回摄氏度和相对湿度百分比 |
| `charger_sy6974b` | `0x6B`，E1001/E1002 的 `i2c_charger` | `seeed_sy6974b.h` · 读取充电状态、输入供电、电流和故障，设置充电开关与电流 |

三个设备都使用 `init_skip`。先按设备名显式初始化，再通过 `esp_board_manager_get_device_handle()` 取得句柄，调用对应的公开 API。每个驱动在初始化时取得 BMGR 主总线的引用，BMGR 会在需要时初始化延迟启用的总线。驱动在反初始化时移除自己的 I2C 设备并归还总线引用。每个 I2C 控制器只由一方管理。E1001/E1002 若在同一条总线上使用原生 BSP，请保持这些 BMGR 设备的延迟初始化。Watcher 的扩展器已由 BMGR 管理 `i2c_board`。在任务上下文调用驱动 API，结束所有调用后再反初始化设备。

充电芯片初始化时接入总线并探测地址。要沿用 BSP 的充电设置，显式调用 `seeed_sy6974b_apply_board_defaults()`。该函数校验芯片型号、复位芯片、关闭看门狗，并设置 960 mA（由 1000 mA 向下取整）和 4208 mV。

本板包使用 BMGR 0.7.6 和 ESP-IDF 6.0，采用 [Apache-2.0](LICENSE) 许可证。XIAO 面板的源码文件保留 Seeed_GFX2 的 MIT 声明。
