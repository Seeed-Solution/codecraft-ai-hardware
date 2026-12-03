// SPDX-License-Identifier: Apache-2.0
#pragma once
#include "esp_err.h"
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/** Start the serial-json-v2 service once during app_main, before using the console. */
esp_err_t codecraft_config_start(void);
/** Read the committed value or its declared default. Secrets are available only locally. */
esp_err_t codecraft_config_get_string(const char *key, char *out, size_t capacity);
esp_err_t codecraft_config_get_integer(const char *key, int64_t *out);

#ifdef __cplusplus
}
#endif
