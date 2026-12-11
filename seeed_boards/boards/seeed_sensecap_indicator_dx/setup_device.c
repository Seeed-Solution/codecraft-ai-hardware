/*
 * SPDX-FileCopyrightText: 2026 Seeed Technology Co., Ltd.
 * SPDX-License-Identifier: Apache-2.0
 */

#include <stdint.h>

#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#include "driver/i2c_master.h"
#include "esp_check.h"
#include "esp_log.h"
#include "esp_rom_sys.h"

#include "esp_board_device.h"

#if __has_include("esp_io_expander_tca95xx_16bit.h")
#include "esp_io_expander_tca95xx_16bit.h"
#endif  /* __has_include("esp_io_expander_tca95xx_16bit.h") */
#if __has_include("esp_lcd_touch_ft5x06.h")
#include "esp_lcd_touch_ft5x06.h"
#endif  /* __has_include("esp_lcd_touch_ft5x06.h") */
#if __has_include("esp_lcd_touch_gt911.h")
#include "esp_lcd_touch_gt911.h"
#endif  /* __has_include("esp_lcd_touch_gt911.h") */

static const char *TAG = "indicator_setup";

#if __has_include("esp_io_expander_tca95xx_16bit.h")
__attribute__((weak)) esp_err_t io_expander_factory_entry_t(i2c_master_bus_handle_t bus,
                                                            const uint16_t addr,
                                                            esp_io_expander_handle_t *expander)
{
    /* devices/sensecap-indicator/targets/bsp/src/bsp_display.c and bsp_touch.c.
     * LCD CS/reset idle high. Pulse touch reset before BMGR probes the bus. */
    const uint32_t lcd_lines = (1U << 4) | (1U << 5);
    const uint32_t touch_reset = 1U << 7;

    ESP_RETURN_ON_ERROR(esp_io_expander_new_i2c_tca95xx_16bit(bus, addr, expander),
                        TAG, "create TCA9535");
    ESP_RETURN_ON_ERROR(esp_io_expander_set_dir(*expander, lcd_lines, IO_EXPANDER_OUTPUT),
                        TAG, "configure LCD CS and reset outputs");
    ESP_RETURN_ON_ERROR(esp_io_expander_set_level(*expander, lcd_lines, 1),
                        TAG, "drive LCD CS and reset high");
    ESP_RETURN_ON_ERROR(esp_io_expander_set_dir(*expander, touch_reset, IO_EXPANDER_OUTPUT),
                        TAG, "configure touch reset output");
    ESP_RETURN_ON_ERROR(esp_io_expander_set_level(*expander, touch_reset, 0),
                        TAG, "assert touch reset");
    esp_rom_delay_us(5000);
    ESP_RETURN_ON_ERROR(esp_io_expander_set_level(*expander, touch_reset, 1),
                        TAG, "release touch reset");
    vTaskDelay(pdMS_TO_TICKS(100) + 1);
    return ESP_OK;
}
#endif

#if __has_include("esp_lcd_touch_ft5x06.h") || __has_include("esp_lcd_touch_gt911.h")
__attribute__((weak)) esp_err_t lcd_touch_factory_entry_t(esp_lcd_panel_io_handle_t io,
                                                          const esp_lcd_touch_config_t *config,
                                                          esp_lcd_touch_handle_t *touch)
{
    uint16_t address;
    ESP_RETURN_ON_ERROR(esp_board_device_get_i2c_effective_addr("lcd_touch", &address),
                        TAG, "get touch I2C address");
    switch (address) {
#if __has_include("esp_lcd_touch_ft5x06.h")
    case 0x90:
    case 0x70:
        return esp_lcd_touch_new_i2c_ft5x06(io, config, touch);
#endif
#if __has_include("esp_lcd_touch_gt911.h")
    case 0xBA:
    case 0x28: {
        esp_lcd_touch_config_t gt911_config = *config;
        gt911_config.process_coordinates = NULL;
        return esp_lcd_touch_new_i2c_gt911(io, &gt911_config, touch);
    }
#endif
    default:
        ESP_LOGE(TAG, "unsupported touch address 0x%02x", (unsigned int)address);
        return ESP_ERR_NOT_SUPPORTED;
    }
}
#endif
