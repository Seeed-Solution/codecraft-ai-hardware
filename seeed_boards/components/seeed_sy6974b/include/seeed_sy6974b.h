/* SPDX-FileCopyrightText: 2026 CodeCraft AI Hardware contributors */
/* SPDX-License-Identifier: Apache-2.0 */

#pragma once

#include <stdbool.h>
#include <stdint.h>
#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct seeed_sy6974b_device *seeed_sy6974b_handle_t;  /*!< BMGR charger_sy6974b handle */

typedef enum {
    SEEED_SY6974B_DISCHARGING,  /*!< No valid input power */
    SEEED_SY6974B_NOT_CHARGING, /*!< Powered, with charging inactive */
    SEEED_SY6974B_PRECHARGE,    /*!< Battery precharge */
    SEEED_SY6974B_FAST_CHARGE,  /*!< Battery fast charge */
    SEEED_SY6974B_FULL,         /*!< Charging complete */
} seeed_sy6974b_status_t;

/**
 * @brief  Apply the reTerminal board's charger defaults in task context.
 *
 *         Verify the part ID, reset, disable the watchdog, and set the charge
 *         current to 960 mA (1000 mA quantized) and voltage to 4208 mV.
 *         A failed write can leave some of the settings applied.
 *
 * @param[in]  charger  Handle obtained from BMGR after initializing charger_sy6974b.
 *
 * @return ESP_OK, ESP_ERR_NOT_FOUND for a wrong part ID, ESP_ERR_INVALID_STATE
 *         for an inactive handle, ESP_ERR_TIMEOUT, or an ESP-IDF I2C error.
 */
esp_err_t seeed_sy6974b_apply_board_defaults(seeed_sy6974b_handle_t charger);

/**
 * @brief  Read the input power and charging state from the system status register.
 *
 * @param[in]   charger  BMGR charger handle.
 * @param[out]  status   Charging state. Unchanged on error.
 *
 * @return ESP_OK, ESP_ERR_INVALID_ARG, ESP_ERR_INVALID_STATE, ESP_ERR_TIMEOUT,
 *         or an ESP-IDF I2C error.
 */
esp_err_t seeed_sy6974b_get_status(seeed_sy6974b_handle_t charger, seeed_sy6974b_status_t *status);

/**
 * @brief  Check for valid input power using the BUS_GD flag.
 *
 * @param[in]   charger  BMGR charger handle.
 * @param[out]  present  True if input power is present. Unchanged on error.
 *
 * @return ESP_OK, ESP_ERR_INVALID_ARG, ESP_ERR_INVALID_STATE, ESP_ERR_TIMEOUT,
 *         or an ESP-IDF I2C error.
 */
esp_err_t seeed_sy6974b_is_input_present(seeed_sy6974b_handle_t charger, bool *present);

/**
 * @brief  Enable or disable battery charging.
 *
 * @param[in]  charger  BMGR charger handle.
 * @param[in]  enabled  True to enable charging.
 *
 * @return ESP_OK, ESP_ERR_NOT_FOUND for a wrong part ID, ESP_ERR_INVALID_STATE,
 *         ESP_ERR_TIMEOUT, or an ESP-IDF I2C error.
 */
esp_err_t seeed_sy6974b_set_charge_enabled(seeed_sy6974b_handle_t charger, bool enabled);

/**
 * @brief  Read the programmed constant-charge current.
 *
 * @param[in]   charger  BMGR charger handle.
 * @param[out]  ma       Charge current in mA. Unchanged on error.
 *
 * @return ESP_OK, ESP_ERR_INVALID_ARG, ESP_ERR_INVALID_STATE, ESP_ERR_TIMEOUT,
 *         or an ESP-IDF I2C error.
 */
esp_err_t seeed_sy6974b_get_charge_current_ma(seeed_sy6974b_handle_t charger, uint16_t *ma);

/**
 * @brief  Set the constant-charge current, capped at 3000 mA and rounded down to a 60 mA step.
 *
 * @param[in]  charger  BMGR charger handle.
 * @param[in]  ma       Requested charge current in mA.
 *
 * @return ESP_OK, ESP_ERR_NOT_FOUND for a wrong part ID, ESP_ERR_INVALID_STATE,
 *         ESP_ERR_TIMEOUT, or an ESP-IDF I2C error.
 */
esp_err_t seeed_sy6974b_set_charge_current_ma(seeed_sy6974b_handle_t charger, uint16_t ma);

/**
 * @brief  Read the raw charger fault register (REG09).
 *
 * @param[in]   charger  BMGR charger handle.
 * @param[out]  faults   Raw bits. Zero means no faults. Unchanged on error.
 *
 * @return ESP_OK, ESP_ERR_INVALID_ARG, ESP_ERR_INVALID_STATE, ESP_ERR_TIMEOUT,
 *         or an ESP-IDF I2C error.
 */
esp_err_t seeed_sy6974b_get_faults(seeed_sy6974b_handle_t charger, uint8_t *faults);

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
esp_err_t seeed_sy6974b_bmgr_init(const char *bus_name, int i2c_addr, int scl_speed_hz, void **handle);

/**
 * @brief  Remove the I2C device and release the BMGR bus reference.
 *
 * @param[in]  handle  Device handle. Finish all driver operations before deinit.
 *
 * @return ESP_OK, ESP_ERR_INVALID_ARG for a NULL handle, or a BMGR or I2C error.
 */
esp_err_t seeed_sy6974b_bmgr_deinit(void *handle);

#ifdef __cplusplus
}
#endif
