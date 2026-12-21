/* SPDX-FileCopyrightText: 2026 CodeCraft AI Hardware contributors */
/* SPDX-License-Identifier: Apache-2.0 */

#include <stdlib.h>

#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"

#include "driver/i2c_master.h"
#include "esp_log.h"

#include "esp_board_periph.h"

#include "seeed_sy6974b.h"

#define SEEED_I2C_TIMEOUT_MS  100

struct seeed_sy6974b_device {
    i2c_master_dev_handle_t  dev;
    const char              *bus_name;
    SemaphoreHandle_t        lock;
};

esp_err_t seeed_sy6974b_bmgr_init(const char *bus_name, int i2c_addr, int scl_speed_hz, void **handle)
{
    if (bus_name == NULL || handle == NULL || i2c_addr < 0 || i2c_addr > 0x7f || scl_speed_hz <= 0) {
        return ESP_ERR_INVALID_ARG;
    }

    struct seeed_sy6974b_device *device = calloc(1, sizeof(*device));
    if (device == NULL) {
        return ESP_ERR_NO_MEM;
    }
    device->lock = xSemaphoreCreateMutex();
    if (device->lock == NULL) {
        free(device);
        return ESP_ERR_NO_MEM;
    }

    void *bus = NULL;
    esp_err_t ret = esp_board_periph_ref_handle(bus_name, &bus);
    if (ret == ESP_OK) {
        ret = i2c_master_probe(bus, i2c_addr, SEEED_I2C_TIMEOUT_MS);
        if (ret == ESP_OK) {
            const i2c_device_config_t config = {
                .dev_addr_length = I2C_ADDR_BIT_LEN_7,
                .device_address = i2c_addr,
                .scl_speed_hz = scl_speed_hz,
            };
            ret = i2c_master_bus_add_device(bus, &config, &device->dev);
        }
        if (ret == ESP_OK) {
            device->bus_name = bus_name;
            *handle = device;
            return ESP_OK;
        }
        esp_err_t unref_ret = esp_board_periph_unref_handle(bus_name);
        if (unref_ret != ESP_OK) {
            ESP_LOGE("seeed_sy6974b", "Release %s after attach failure: %s", bus_name, esp_err_to_name(unref_ret));
        }
    }

    vSemaphoreDelete(device->lock);
    free(device);
    return ret;
}

esp_err_t seeed_sy6974b_bmgr_deinit(void *handle)
{
    struct seeed_sy6974b_device *device = handle;
    if (device == NULL) {
        return ESP_ERR_INVALID_ARG;
    }
    if (device->dev != NULL) {
        esp_err_t ret = i2c_master_bus_rm_device(device->dev);
        if (ret != ESP_OK) {
            return ret;
        }
        device->dev = NULL;
    }

    esp_err_t ret = esp_board_periph_unref_handle(device->bus_name);
    if (ret != ESP_OK) {
        return ret;
    }
    vSemaphoreDelete(device->lock);
    free(device);
    return ESP_OK;
}

static esp_err_t sy6974b_lock(struct seeed_sy6974b_device *device)
{
    if (device == NULL || device->dev == NULL) {
        return ESP_ERR_INVALID_STATE;
    }
    TickType_t wait = pdMS_TO_TICKS(SEEED_I2C_TIMEOUT_MS);
    return xSemaphoreTake(device->lock, wait > 0 ? wait : 1) == pdTRUE ? ESP_OK : ESP_ERR_TIMEOUT;
}

/* Register protocol and board defaults adapted from
 * devices/reterminal-e1001/targets/bsp/src/bsp_charger.c (Apache-2.0). */
#define SY6974B_REG_POWER_CONFIG     0x01
#define SY6974B_REG_CHARGE_CURRENT   0x02
#define SY6974B_REG_CHARGE_VOLTAGE   0x04
#define SY6974B_REG_CHARGE_CONTROL   0x05
#define SY6974B_REG_STATUS           0x08
#define SY6974B_REG_FAULT            0x09
#define SY6974B_REG_INPUT            0x0a
#define SY6974B_REG_ID               0x0b

#define SY6974B_CHG_CONFIG            (1U << 4)
#define SY6974B_ICHG_MASK             0x3f
#define SY6974B_VREG_MASK             0xf8
#define SY6974B_VREG_SHIFT            3
#define SY6974B_WATCHDOG_MASK         0x30
#define SY6974B_CHRG_STAT_MASK        0x18
#define SY6974B_CHRG_STAT_SHIFT       3
#define SY6974B_PG_STAT               (1U << 2)
#define SY6974B_BUS_GD                (1U << 7)
#define SY6974B_REG_RST               (1U << 7)
#define SY6974B_PART_MASK             0x78
#define SY6974B_PART_VALUE            (0x8U << 3)

#define SY6974B_ICHG_STEP_MA          60
#define SY6974B_ICHG_MAX_MA           3000
#define SY6974B_VREG_BASE_MV          3856
#define SY6974B_VREG_STEP_MV          32
#define SY6974B_BOARD_ICHG_MA         1000
#define SY6974B_BOARD_VREG_MV         4208

static esp_err_t sy6974b_read_reg(seeed_sy6974b_handle_t charger, uint8_t reg, uint8_t *value)
{
    return i2c_master_transmit_receive(charger->dev, &reg, 1, value, 1, SEEED_I2C_TIMEOUT_MS);
}

static esp_err_t sy6974b_update_reg(seeed_sy6974b_handle_t charger, uint8_t reg, uint8_t mask, uint8_t value)
{
    uint8_t current;
    esp_err_t ret = sy6974b_read_reg(charger, reg, &current);
    if (ret != ESP_OK) {
        return ret;
    }
    const uint8_t data[] = {reg, (current & ~mask) | (value & mask)};
    return i2c_master_transmit(charger->dev, data, sizeof(data), SEEED_I2C_TIMEOUT_MS);
}

static esp_err_t sy6974b_check_id(seeed_sy6974b_handle_t charger)
{
    uint8_t id;
    esp_err_t ret = sy6974b_read_reg(charger, SY6974B_REG_ID, &id);
    if (ret == ESP_OK && (id & SY6974B_PART_MASK) != SY6974B_PART_VALUE) {
        return ESP_ERR_NOT_FOUND;
    }
    return ret;
}

static esp_err_t sy6974b_read(seeed_sy6974b_handle_t charger, uint8_t reg, uint8_t *value)
{
    if (value == NULL) {
        return ESP_ERR_INVALID_ARG;
    }
    esp_err_t ret = sy6974b_lock(charger);
    if (ret != ESP_OK) {
        return ret;
    }
    uint8_t result;
    ret = sy6974b_read_reg(charger, reg, &result);
    if (ret == ESP_OK) {
        *value = result;
    }
    xSemaphoreGive(charger->lock);
    return ret;
}

static esp_err_t sy6974b_update(seeed_sy6974b_handle_t charger, uint8_t reg, uint8_t mask, uint8_t value)
{
    esp_err_t ret = sy6974b_lock(charger);
    if (ret != ESP_OK) {
        return ret;
    }
    ret = sy6974b_check_id(charger);
    if (ret == ESP_OK) {
        ret = sy6974b_update_reg(charger, reg, mask, value);
    }
    xSemaphoreGive(charger->lock);
    return ret;
}

esp_err_t seeed_sy6974b_apply_board_defaults(seeed_sy6974b_handle_t charger)
{
    esp_err_t ret = sy6974b_lock(charger);
    if (ret != ESP_OK) {
        return ret;
    }
    ret = sy6974b_check_id(charger);
    if (ret == ESP_OK) {
        ret = sy6974b_update_reg(charger, SY6974B_REG_ID, SY6974B_REG_RST, SY6974B_REG_RST);
    }
    if (ret == ESP_OK) {
        vTaskDelay(pdMS_TO_TICKS(10) + 1);
        ret = sy6974b_update_reg(charger, SY6974B_REG_CHARGE_CONTROL, SY6974B_WATCHDOG_MASK, 0);
    }
    if (ret == ESP_OK) {
        ret = sy6974b_update_reg(charger, SY6974B_REG_CHARGE_CURRENT, SY6974B_ICHG_MASK,
                                 SY6974B_BOARD_ICHG_MA / SY6974B_ICHG_STEP_MA);
    }
    if (ret == ESP_OK) {
        uint8_t voltage = ((SY6974B_BOARD_VREG_MV - SY6974B_VREG_BASE_MV) / SY6974B_VREG_STEP_MV)
                          << SY6974B_VREG_SHIFT;
        ret = sy6974b_update_reg(charger, SY6974B_REG_CHARGE_VOLTAGE, SY6974B_VREG_MASK, voltage);
    }
    xSemaphoreGive(charger->lock);
    return ret;
}

esp_err_t seeed_sy6974b_get_status(seeed_sy6974b_handle_t charger, seeed_sy6974b_status_t *status)
{
    if (status == NULL) {
        return ESP_ERR_INVALID_ARG;
    }
    uint8_t reg;
    esp_err_t ret = sy6974b_read(charger, SY6974B_REG_STATUS, &reg);
    if (ret == ESP_OK) {
        const seeed_sy6974b_status_t charging[] = {
            SEEED_SY6974B_NOT_CHARGING,
            SEEED_SY6974B_PRECHARGE,
            SEEED_SY6974B_FAST_CHARGE,
            SEEED_SY6974B_FULL,
        };
        *status = (reg & SY6974B_PG_STAT) ? charging[(reg & SY6974B_CHRG_STAT_MASK) >> SY6974B_CHRG_STAT_SHIFT]
                                         : SEEED_SY6974B_DISCHARGING;
    }
    return ret;
}

esp_err_t seeed_sy6974b_is_input_present(seeed_sy6974b_handle_t charger, bool *present)
{
    if (present == NULL) {
        return ESP_ERR_INVALID_ARG;
    }
    uint8_t reg;
    esp_err_t ret = sy6974b_read(charger, SY6974B_REG_INPUT, &reg);
    if (ret == ESP_OK) {
        *present = (reg & SY6974B_BUS_GD) != 0;
    }
    return ret;
}

esp_err_t seeed_sy6974b_set_charge_enabled(seeed_sy6974b_handle_t charger, bool enabled)
{
    return sy6974b_update(charger, SY6974B_REG_POWER_CONFIG, SY6974B_CHG_CONFIG,
                          enabled ? SY6974B_CHG_CONFIG : 0);
}

esp_err_t seeed_sy6974b_get_charge_current_ma(seeed_sy6974b_handle_t charger, uint16_t *ma)
{
    if (ma == NULL) {
        return ESP_ERR_INVALID_ARG;
    }
    uint8_t reg;
    esp_err_t ret = sy6974b_read(charger, SY6974B_REG_CHARGE_CURRENT, &reg);
    if (ret == ESP_OK) {
        *ma = (reg & SY6974B_ICHG_MASK) * SY6974B_ICHG_STEP_MA;
    }
    return ret;
}

esp_err_t seeed_sy6974b_set_charge_current_ma(seeed_sy6974b_handle_t charger, uint16_t ma)
{
    if (ma > SY6974B_ICHG_MAX_MA) {
        ma = SY6974B_ICHG_MAX_MA;
    }
    return sy6974b_update(charger, SY6974B_REG_CHARGE_CURRENT, SY6974B_ICHG_MASK,
                          ma / SY6974B_ICHG_STEP_MA);
}

esp_err_t seeed_sy6974b_get_faults(seeed_sy6974b_handle_t charger, uint8_t *faults)
{
    return sy6974b_read(charger, SY6974B_REG_FAULT, faults);
}
