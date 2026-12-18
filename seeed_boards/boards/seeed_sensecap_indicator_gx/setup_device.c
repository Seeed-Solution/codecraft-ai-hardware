/*
 * SPDX-FileCopyrightText: 2026 Seeed Technology Co., Ltd.
 * SPDX-License-Identifier: Apache-2.0
 */

#include <stdint.h>
#include <stdlib.h>

#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#include "driver/i2c_master.h"
#include "esp_check.h"
#include "esp_lcd_panel_interface.h"
#include "esp_lcd_panel_io.h"
#include "esp_lcd_panel_rgb.h"
#include "esp_log.h"
#include "esp_rom_sys.h"
#include "sdkconfig.h"

#include "dev_display_lcd.h"
#include "esp_board_device.h"
#include "esp_board_manager.h"
#include "esp_board_manager_defs.h"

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

#if __has_include("esp_lcd_touch_ft5x06.h")
/* bsp_touch.c maps GX FT6336U pixels about 479 and drops out-of-range points. */
static void gx_touch_coordinates(esp_lcd_touch_handle_t touch, uint16_t *x, uint16_t *y,
                                 uint16_t *strength, uint8_t *count, uint8_t maximum)
{
    (void)touch;
    uint8_t valid = 0;
    for (uint8_t i = 0; i < *count && i < maximum; ++i) {
        if (x[i] >= 480 || y[i] >= 480) {
            continue;
        }
        x[valid] = 479 - x[i];
        y[valid] = 479 - y[i];
        if (strength) {
            strength[valid] = strength[i];
        }
        ++valid;
    }
    *count = valid;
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
    case 0x70: {
        esp_lcd_touch_config_t gx_config = *config;
        gx_config.process_coordinates = gx_touch_coordinates;
        return esp_lcd_touch_new_i2c_ft5x06(io, &gx_config, touch);
    }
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

#if CONFIG_ESP_BOARD_DEV_DISPLAY_LCD_SUB_RGB_3WIRE_SPI_SUPPORT

typedef struct {
    uint8_t command;
    uint8_t data[16];
    uint8_t size;
    uint8_t delay_ms;
} gx_panel_command_t;

/* devices/sensecap-indicator/targets/bsp/src/bsp_display.c transcribes the
 * vendor lcd_panel_st7701s_init() sequence for the GX panel. */
static const gx_panel_command_t gx_commands[] = {
    {0xFF, {0x77, 0x01, 0x00, 0x00, 0x10}, 5, 0},
    {0xC0, {0x3B, 0x00}, 2, 0},                       /* 480x480 */
    {0xC1, {0x0D, 0x02}, 2, 0},
    {0xC2, {0x31, 0x05}, 2, 0},
    {0xC7, {0x04}, 1, 0},
    {0xCD, {0x08}, 1, 0},
    {0xB0, {0x00, 0x11, 0x18, 0x0E, 0x11, 0x06, 0x07, 0x08,
            0x07, 0x22, 0x04, 0x12, 0x0F, 0xAA, 0x31, 0x18}, 16, 0},
    {0xB1, {0x00, 0x11, 0x19, 0x0E, 0x12, 0x07, 0x08, 0x08,
            0x08, 0x22, 0x04, 0x11, 0x11, 0xA9, 0x32, 0x18}, 16, 0},
    {0xFF, {0x77, 0x01, 0x00, 0x00, 0x11}, 5, 0},
    {0xB0, {0x60}, 1, 0},
    {0xB1, {0x32}, 1, 0},
    {0xB2, {0x07}, 1, 0},
    {0xB3, {0x80}, 1, 0},
    {0xB5, {0x49}, 1, 0},
    {0xB7, {0x85}, 1, 0},
    {0xB8, {0x21}, 1, 0},
    {0xC1, {0x78}, 1, 0},
    {0xC2, {0x78}, 1, 20},
    {0xE0, {0x00, 0x1B, 0x02}, 3, 0},
    {0xE1, {0x08, 0xA0, 0x00, 0x00, 0x07, 0xA0, 0x00, 0x00,
            0x00, 0x44, 0x44}, 11, 0},
    {0xE2, {0x11, 0x11, 0x44, 0x44, 0xED, 0xA0, 0x00, 0x00,
            0xEC, 0xA0, 0x00, 0x00}, 12, 0},
    {0xE3, {0x00, 0x00, 0x11, 0x11}, 4, 0},
    {0xE4, {0x44, 0x44}, 2, 0},
    {0xE5, {0x0A, 0xE9, 0xD8, 0xA0, 0x0C, 0xEB, 0xD8, 0xA0,
            0x0E, 0xED, 0xD8, 0xA0, 0x10, 0xEF, 0xD8, 0xA0}, 16, 0},
    {0xE6, {0x00, 0x00, 0x11, 0x11}, 4, 0},
    {0xE7, {0x44, 0x44}, 2, 0},
    {0xE8, {0x09, 0xE8, 0xD8, 0xA0, 0x0B, 0xEA, 0xD8, 0xA0,
            0x0D, 0xEC, 0xD8, 0xA0, 0x0F, 0xEE, 0xD8, 0xA0}, 16, 0},
    {0xEB, {0x02, 0x00, 0xE4, 0xE4, 0x88, 0x00, 0x40}, 7, 0},
    {0xEC, {0x3C, 0x00}, 2, 0},
    {0xED, {0xAB, 0x89, 0x76, 0x54, 0x02, 0xFF, 0xFF, 0xFF,
            0xFF, 0xFF, 0xFF, 0x20, 0x45, 0x67, 0x98, 0xBA}, 16, 0},
    {0x36, {0x10}, 1, 0},
    {0xFF, {0x77, 0x01, 0x00, 0x00, 0x13}, 5, 0},
    {0xE5, {0xE4}, 1, 0},
    {0xFF, {0x77, 0x01, 0x00, 0x00, 0x00}, 5, 0},
    {0x3A, {0x60}, 1, 0},                             /* RGB666 */
    {0x21, {0}, 0, 0},                                /* inversion on */
    {0x11, {0}, 0, 120},                              /* sleep out */
    {0x29, {0}, 0, 120},                              /* display on */
};

typedef struct {
    esp_lcd_panel_io_handle_t io;
    esp_err_t (*init)(esp_lcd_panel_t *panel);
    esp_err_t (*del)(esp_lcd_panel_t *panel);
} gx_panel_context_t;

static esp_err_t gx_panel_init(esp_lcd_panel_t *panel)
{
    gx_panel_context_t *ctx = panel->user_data;

    /* The GX BSP starts the RGB stream before sending the command sequence.
     * Its command prefix is a separate 9-bit frame with its own CS pulse. */
    ESP_RETURN_ON_ERROR(ctx->init(panel), TAG, "start RGB panel");
    for (size_t i = 0; i < sizeof(gx_commands) / sizeof(gx_commands[0]); ++i) {
        const gx_panel_command_t *cmd = &gx_commands[i];
        ESP_RETURN_ON_ERROR(esp_lcd_panel_io_tx_param(ctx->io, 0x00, NULL, 0),
                            TAG, "send ST7701S command prefix");
        ESP_RETURN_ON_ERROR(esp_lcd_panel_io_tx_param(ctx->io, cmd->command, cmd->data, cmd->size),
                            TAG, "send ST7701S command 0x%02x", (unsigned int)cmd->command);
        if (cmd->delay_ms) {
            vTaskDelay(pdMS_TO_TICKS(cmd->delay_ms) + 1);
        }
    }
    return ESP_OK;
}

static esp_err_t gx_panel_del(esp_lcd_panel_t *panel)
{
    gx_panel_context_t *ctx = panel->user_data;
    esp_err_t ret = ctx->del(panel);
    if (ret == ESP_OK) {
        free(ctx);
    }
    return ret;
}

__attribute__((weak)) esp_err_t lcd_panel_factory_entry_t(esp_lcd_panel_io_handle_t io,
                                                          const esp_lcd_panel_dev_config_t *config,
                                                          esp_lcd_panel_handle_t *panel)
{
    (void)config;
    void *device_config = NULL;
    ESP_RETURN_ON_ERROR(esp_board_manager_get_device_config(ESP_BOARD_DEVICE_NAME_DISPLAY_LCD,
                                                            &device_config),
                        TAG, "get GX RGB config");
    const dev_display_lcd_config_t *lcd = device_config;
    gx_panel_context_t *ctx = calloc(1, sizeof(*ctx));
    ESP_RETURN_ON_FALSE(ctx, ESP_ERR_NO_MEM, TAG, "allocate GX panel context");
    esp_err_t ret = esp_lcd_new_rgb_panel(&lcd->sub_cfg.rgb_3wire_spi.rgb_panel_config, panel);
    if (ret != ESP_OK) {
        free(ctx);
        return ret;
    }

    ctx->io = io;
    ctx->init = (*panel)->init;
    ctx->del = (*panel)->del;
    (*panel)->user_data = ctx;
    (*panel)->init = gx_panel_init;
    (*panel)->del = gx_panel_del;
    return ESP_OK;
}
#endif
