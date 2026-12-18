/* SPDX-FileCopyrightText: 2026 CodeCraft AI Hardware contributors */
/* SPDX-License-Identifier: Apache-2.0 */

#include "sdkconfig.h"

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

#if CONFIG_ESP_BOARD_DEV_CUSTOM_SUPPORT && __has_include("gen_board_device_custom.h") && __has_include("seeed_sht4x.h")
#include "esp_board_entry.h"
#include "gen_board_device_custom.h"
#include "seeed_sht4x.h"

static int sht4x_bmgr_init(void *cfg, int cfg_size, void **handle)
{
    const dev_custom_sensor_sht4x_config_t *config = cfg;
    if (config == NULL || cfg_size != sizeof(*config) || config->peripheral_count != 1) {
        return ESP_ERR_INVALID_ARG;
    }
    return seeed_sht4x_bmgr_init(config->peripheral_name, config->i2c_addr, config->scl_speed_hz, handle);
}

CUSTOM_DEVICE_IMPLEMENT(sensor_sht4x, sht4x_bmgr_init, seeed_sht4x_bmgr_deinit);
#endif

#if CONFIG_ESP_BOARD_DEV_CUSTOM_SUPPORT && __has_include("gen_board_device_custom.h") && __has_include("seeed_sy6974b.h")
#include "esp_board_entry.h"
#include "gen_board_device_custom.h"
#include "seeed_sy6974b.h"

static int sy6974b_bmgr_init(void *cfg, int cfg_size, void **handle)
{
    const dev_custom_charger_sy6974b_config_t *config = cfg;
    if (config == NULL || cfg_size != sizeof(*config) || config->peripheral_count != 1) {
        return ESP_ERR_INVALID_ARG;
    }
    return seeed_sy6974b_bmgr_init(config->peripheral_name, config->i2c_addr, config->scl_speed_hz, handle);
}

CUSTOM_DEVICE_IMPLEMENT(charger_sy6974b, sy6974b_bmgr_init, seeed_sy6974b_bmgr_deinit);
#endif
