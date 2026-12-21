/* SPDX-FileCopyrightText: 2026 CodeCraft AI Hardware contributors */
/* SPDX-License-Identifier: Apache-2.0 */

#pragma once

#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct seeed_sht4x_device *seeed_sht4x_handle_t;  /*!< BMGR sensor_sht4x handle */

/**
 * @brief  Measure temperature and relative humidity in task context.
 *
 *         A per-device mutex serializes the command, conversion and read.
 *         The humidity is clipped to 0–100 percent.
 *
 * @param[in]   sensor    Handle obtained from BMGR after initializing sensor_sht4x.
 * @param[out]  temp_c    Temperature in degrees Celsius. Unchanged on error.
 * @param[out]  rh_pct    Relative humidity in percent. Unchanged on error.
 *
 * @return ESP_OK, ESP_ERR_INVALID_ARG for NULL outputs, ESP_ERR_INVALID_STATE
 *         for an inactive handle, ESP_ERR_INVALID_CRC for a corrupt reading,
 *         ESP_ERR_TIMEOUT for a lock timeout, or an ESP-IDF I2C error.
 */
esp_err_t seeed_sht4x_read(seeed_sht4x_handle_t sensor, float *temp_c, float *rh_pct);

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
esp_err_t seeed_sht4x_bmgr_init(const char *bus_name, int i2c_addr, int scl_speed_hz, void **handle);

/**
 * @brief  Remove the I2C device and release the BMGR bus reference.
 *
 * @param[in]  handle  Device handle. Finish all driver operations before deinit.
 *
 * @return ESP_OK, ESP_ERR_INVALID_ARG for a NULL handle, or a BMGR or I2C error.
 */
esp_err_t seeed_sht4x_bmgr_deinit(void *handle);

#ifdef __cplusplus
}
#endif
