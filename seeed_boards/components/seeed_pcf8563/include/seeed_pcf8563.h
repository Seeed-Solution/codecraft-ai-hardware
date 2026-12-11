/* SPDX-FileCopyrightText: 2026 CodeCraft AI Hardware contributors */
/* SPDX-License-Identifier: Apache-2.0 */

#pragma once

#include <time.h>
#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct seeed_pcf8563_device *seeed_pcf8563_handle_t;  /*!< BMGR rtc_pcf8563 handle */

/**
 * @brief  Read and decode the PCF8563 calendar.
 *
 * @param[in]   rtc   Handle obtained from BMGR after initializing rtc_pcf8563.
 * @param[out]  time  Calendar in the range 2000–2099. Unchanged on error.
 *
 * @return
 *      - ESP_OK                Calendar read.
 *      - ESP_ERR_INVALID_ARG   NULL output.
 *      - ESP_ERR_INVALID_STATE Inactive handle or voltage-low flag set.
 *      - ESP_ERR_INVALID_RESPONSE Invalid BCD or calendar field.
 *      - Other ESP-IDF I2C errors.
 */
esp_err_t seeed_pcf8563_get_time(seeed_pcf8563_handle_t rtc, struct tm *time);

/**
 * @brief  Set the PCF8563 calendar in the range 2000–2099.
 *
 * @param[in]  rtc   Handle obtained from BMGR after initializing rtc_pcf8563.
 * @param[in]  time  Calendar with tm_year 100–199, tm_mon 0–11 and tm_wday 0–6.
 *
 * @return ESP_OK, ESP_ERR_INVALID_ARG for invalid fields, ESP_ERR_INVALID_STATE
 *         for an inactive handle, or an ESP-IDF I2C error.
 */
esp_err_t seeed_pcf8563_set_time(seeed_pcf8563_handle_t rtc, const struct tm *time);

/**
 * @brief  Reference a BMGR I2C master bus, probe the chip, and attach the device.
 *
 * @param[in]   bus_name      BMGR peripheral name. Keep the string valid until deinit.
 * @param[in]   i2c_addr      Seven-bit I2C address.
 * @param[in]   scl_speed_hz  I2C clock in Hz.
 * @param[out]  handle        Device handle. Unchanged on error.
 *
 * @return ESP_OK, ESP_ERR_INVALID_ARG, ESP_ERR_NO_MEM, or a BMGR or I2C error.
 */
esp_err_t seeed_pcf8563_bmgr_init(const char *bus_name, int i2c_addr, int scl_speed_hz, void **handle);

/**
 * @brief  Remove the I2C device and release the BMGR bus reference.
 *
 * @param[in]  handle  Device handle. Finish all driver operations before deinit.
 *
 * @return ESP_OK, ESP_ERR_INVALID_ARG for a NULL handle, or a BMGR or I2C error.
 */
esp_err_t seeed_pcf8563_bmgr_deinit(void *handle);

#ifdef __cplusplus
}
#endif
