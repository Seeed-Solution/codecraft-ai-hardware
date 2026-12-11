/*
 * Copyright (c) 2026 CodeCraft AI Hardware contributors.
 * SPDX-License-Identifier: Apache-2.0
 */

#include <stdint.h>
#include <stdlib.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "driver/i2c_master.h"
#include "esp_check.h"
#include "esp_err.h"
#include "esp_lcd_panel_vendor.h"
#include "sdkconfig.h"
#include "dev_button.h"
#include "esp_board_device.h"
#include "esp_board_manager.h"
#include "esp_io_expander.h"
#include "esp_io_expander_tca95xx_16bit.h"
#include "esp_lcd_spd2010.h"
#include "esp_lcd_touch_spd2010.h"

static const char *TAG = "watcher_setup";

/* devices/sensecap-watcher/targets/bsp/include/bsp_pins.h and src/bsp_camera.c
 * assert IO10 before any device rails to keep the board on from battery. */
__attribute__((weak)) esp_err_t io_expander_factory_entry_t(i2c_master_bus_handle_t bus,
                                                            const uint16_t addr,
                                                            esp_io_expander_handle_t *expander)
{
    const uint32_t system_hold = 1U << 10;

    ESP_RETURN_ON_ERROR(esp_io_expander_new_i2c_tca95xx_16bit(bus, addr, expander),
                        TAG, "create PCA9535");
    ESP_RETURN_ON_ERROR(esp_io_expander_set_dir(*expander, system_hold, IO_EXPANDER_OUTPUT),
                        TAG, "configure system hold output");
    ESP_RETURN_ON_ERROR(esp_io_expander_set_level(*expander, system_hold, 1),
                        TAG, "assert system hold");
    vTaskDelay(pdMS_TO_TICKS(100) + 1);
    return ESP_OK;
}

typedef struct {
    button_driver_t           base;
    esp_io_expander_handle_t  expander;
} watcher_knob_button_t;

static uint8_t watcher_knob_button_get_level(button_driver_t *driver)
{
    const watcher_knob_button_t *button = (const watcher_knob_button_t *)driver;
    uint32_t level;
    /* devices/sensecap-watcher/targets/bsp/src/bsp_knob.c: IO3 is active-low.
     * button_driver_t expects 1 for pressed. Treat a read error as released. */
    return esp_io_expander_get_level(button->expander, 1U << 3, &level) == ESP_OK && level == 0;
}

static esp_err_t watcher_knob_button_delete(button_driver_t *driver)
{
    free(driver);
    return ESP_OK;
}

static button_driver_t *watcher_knob_button_create(const dev_button_config_t *config)
{
    (void)config;
    void *handle = NULL;
    if (esp_board_manager_get_device_handle("gpio_expander", &handle) != ESP_OK || handle == NULL) {
        return NULL;
    }
    esp_io_expander_handle_t const *expander = handle;
    if (*expander == NULL) {
        return NULL;
    }

    watcher_knob_button_t *button = calloc(1, sizeof(*button));
    if (button == NULL) {
        return NULL;
    }
    /* The device dependency keeps the expander alive while the button polls. */
    button->expander = *expander;
    button->base.get_key_level = watcher_knob_button_get_level;
    button->base.del = watcher_knob_button_delete;
    return &button->base;
}

DEVICE_EXTRA_FUNC_REGISTER(knob_button, watcher_knob_button_create);

/* devices/sensecap-watcher/targets/bsp/src/bsp_display.c selects QSPI. */
__attribute__((weak)) esp_err_t lcd_panel_factory_entry_t(esp_lcd_panel_io_handle_t io,
                                                          const esp_lcd_panel_dev_config_t *config,
                                                          esp_lcd_panel_handle_t *panel)
{
    spd2010_vendor_config_t vendor_config = {
        .flags.use_qspi_interface = 1,
    };
    esp_lcd_panel_dev_config_t panel_config = *config;
    panel_config.vendor_config = &vendor_config;
    return esp_lcd_new_panel_spd2010(io, &panel_config, panel);
}

/* The Registry driver uses BMGR's panel IO. The native BSP uses an I2C device handle. */
__attribute__((weak)) esp_err_t lcd_touch_factory_entry_t(esp_lcd_panel_io_handle_t io,
                                                          const esp_lcd_touch_config_t *config,
                                                          esp_lcd_touch_handle_t *touch)
{
    return esp_lcd_touch_new_i2c_spd2010(io, config, touch);
}

#if CONFIG_ESP_BOARD_DEV_CUSTOM_SUPPORT && __has_include("gen_board_device_custom.h") && __has_include("seeed_pcf8563.h")
#include "esp_board_entry.h"
#include "gen_board_device_custom.h"
#include "seeed_pcf8563.h"

static int pcf8563_bmgr_init(void *cfg, int cfg_size, void **handle)
{
    const dev_custom_rtc_pcf8563_config_t *config = cfg;
    if (config == NULL || cfg_size != sizeof(*config) || config->peripheral_count != 1) {
        return ESP_ERR_INVALID_ARG;
    }
    return seeed_pcf8563_bmgr_init(config->peripheral_name, config->i2c_addr, config->scl_speed_hz, handle);
}

CUSTOM_DEVICE_IMPLEMENT(rtc_pcf8563, pcf8563_bmgr_init, seeed_pcf8563_bmgr_deinit);
#endif
