// SPDX-License-Identifier: Apache-2.0
// Peripheral-only fixtures execute app_main without a physical serial or NVS device.
#include "codecraft_config.h"
esp_err_t codecraft_config_start(void) { return ESP_OK; }
