/*
 * Copyright (c) 2026 CodeCraft AI Hardware contributors.
 * SPDX-License-Identifier: Apache-2.0
 *
 * The panel register table incorporates Seeed_GFX2 (MIT), as recorded in
 * devices/xiao-s3-147/targets/bsp/src/bsp_display.c. Seeed_GFX2 notice:
 *
 * Copyright (c) 2026 Seeed Studio
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in all
 * copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
 * SOFTWARE.
 */

#include <stdint.h>
#include <stdlib.h>

#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "driver/gpio.h"
#include "esp_check.h"
#include "esp_lcd_panel_commands.h"
#include "esp_lcd_panel_interface.h"
#include "esp_lcd_panel_io.h"
#include "esp_lcd_panel_ops.h"
#include "esp_lcd_panel_vendor.h"

static const char *TAG = "xiao_lcd";

typedef struct {
    esp_lcd_panel_io_handle_t io;
    esp_err_t (*init)(esp_lcd_panel_t *panel);
    esp_err_t (*del)(esp_lcd_panel_t *panel);
} xiao_panel_context_t;

/* BSP register table and sleep-out delay. Seeed_GFX2 6df0c550,
 * src/driver/tft/Driver_JD9853A.cpp, sets portrait MADCTL to MX | BGR. */
static const struct {
    uint8_t command;
    uint8_t size;
    uint8_t data[14];
} panel_registers[] = {
    {0x13, 0, {0}},
    {0xb6, 2, {0x0a, 0x82}},
    {0xb0, 2, {0x00, 0xe0}},
    {LCD_CMD_COLMOD, 1, {0x55}},
    {0xb2, 5, {0x0c, 0x0c, 0x00, 0x33, 0x33}},
    {0xb7, 1, {0x35}},
    {0xbb, 1, {0x28}},
    {0xc0, 1, {0x0c}},
    {0xc2, 2, {0x01, 0xff}},
    {0xc3, 1, {0x10}},
    {0xc4, 1, {0x20}},
    {0xc6, 1, {0x0f}},
    {0xd0, 2, {0xa4, 0xa1}},
    {0xe0, 14, {0xd0, 0x00, 0x02, 0x07, 0x0a, 0x28, 0x32, 0x44, 0x42, 0x06, 0x0e, 0x12, 0x14, 0x17}},
    {0xe1, 14, {0xd0, 0x00, 0x02, 0x07, 0x0a, 0x28, 0x31, 0x54, 0x47, 0x0e, 0x1c, 0x17, 0x1b, 0x1e}},
};

static esp_err_t xiao_panel_init(esp_lcd_panel_t *panel)
{
    xiao_panel_context_t *context = panel->user_data;
    /* As in the native BSP, send the JD9853A settings after ST7789 init.
     * ST7789 init writes RAMCTRL (0xb0) and would otherwise replace the board value. */
    ESP_RETURN_ON_ERROR(context->init(panel), TAG, "ST7789 init");
    ESP_RETURN_ON_ERROR(esp_lcd_panel_io_tx_param(context->io, LCD_CMD_SLPOUT, NULL, 0),
                        TAG, "sleep out");
    vTaskDelay(pdMS_TO_TICKS(120));
    for (size_t i = 0; i < sizeof(panel_registers) / sizeof(panel_registers[0]); ++i) {
        ESP_RETURN_ON_ERROR(esp_lcd_panel_io_tx_param(context->io, panel_registers[i].command,
                                                    panel_registers[i].data, panel_registers[i].size),
                            TAG, "panel register 0x%02x", panel_registers[i].command);
    }
    return esp_lcd_panel_invert_color(panel, false);
}

static esp_err_t xiao_panel_del(esp_lcd_panel_t *panel)
{
    xiao_panel_context_t *context = panel->user_data;
    ESP_RETURN_ON_ERROR(context->del(panel), TAG, "ST7789 delete");
    free(context);
    return ESP_OK;
}

__attribute__((weak)) esp_err_t lcd_panel_factory_entry_t(esp_lcd_panel_io_handle_t io,
                                                          const esp_lcd_panel_dev_config_t *config,
                                                          esp_lcd_panel_handle_t *panel)
{
    const gpio_num_t reset = config->reset_gpio_num;
    const int active = config->flags.reset_active_high;

    /* The LCD and touch share reset. Preserve the BSP's single 20 ms pulse
     * and 120 ms recovery instead of letting the panel driver reset it again. */
    ESP_RETURN_ON_ERROR(gpio_set_level(reset, active), TAG, "set reset");
    ESP_RETURN_ON_ERROR(gpio_set_direction(reset, GPIO_MODE_OUTPUT), TAG, "drive reset");
    vTaskDelay(pdMS_TO_TICKS(20));
    ESP_RETURN_ON_ERROR(gpio_set_level(reset, !active), TAG, "release reset");
    vTaskDelay(pdMS_TO_TICKS(120));

    esp_lcd_panel_dev_config_t panel_config = *config;
    panel_config.reset_gpio_num = GPIO_NUM_NC;

    xiao_panel_context_t *context = malloc(sizeof(*context));
    ESP_RETURN_ON_FALSE(context, ESP_ERR_NO_MEM, TAG, "panel context");
    esp_err_t ret = esp_lcd_new_panel_st7789(io, &panel_config, panel);
    if (ret != ESP_OK) {
        free(context);
        return ret;
    }
    *context = (xiao_panel_context_t) {
        .io = io,
        .init = (*panel)->init,
        .del = (*panel)->del,
    };
    (*panel)->user_data = context;
    (*panel)->init = xiao_panel_init;
    (*panel)->del = xiao_panel_del;
    return esp_lcd_panel_set_gap(*panel, 34, 0);
}
