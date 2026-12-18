/* SPDX-FileCopyrightText: Meta Platforms, Inc. and affiliates */
/* SPDX-FileCopyrightText: 2026 CodeCraft AI Hardware contributors */
/* SPDX-License-Identifier: Apache-2.0 */

#include <stdlib.h>

#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"

#include "driver/i2c_master.h"
#include "esp_log.h"

#include "esp_board_periph.h"

#include "seeed_sht4x.h"

#define SEEED_I2C_TIMEOUT_MS  100

struct seeed_sht4x_device {
    i2c_master_dev_handle_t  dev;
    const char              *bus_name;
    SemaphoreHandle_t        lock;
};

esp_err_t seeed_sht4x_bmgr_init(const char *bus_name, int i2c_addr, int scl_speed_hz, void **handle)
{
    if (bus_name == NULL || handle == NULL || i2c_addr < 0 || i2c_addr > 0x7f || scl_speed_hz <= 0) {
        return ESP_ERR_INVALID_ARG;
    }

    struct seeed_sht4x_device *device = calloc(1, sizeof(*device));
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
            ESP_LOGE("seeed_sht4x", "Release %s after attach failure: %s", bus_name, esp_err_to_name(unref_ret));
        }
    }

    vSemaphoreDelete(device->lock);
    free(device);
    return ret;
}

esp_err_t seeed_sht4x_bmgr_deinit(void *handle)
{
    struct seeed_sht4x_device *device = handle;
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

static esp_err_t sht4x_lock(struct seeed_sht4x_device *device)
{
    if (device == NULL || device->dev == NULL) {
        return ESP_ERR_INVALID_STATE;
    }
    TickType_t wait = pdMS_TO_TICKS(SEEED_I2C_TIMEOUT_MS);
    return xSemaphoreTake(device->lock, wait > 0 ? wait : 1) == pdTRUE ? ESP_OK : ESP_ERR_TIMEOUT;
}

/* Protocol and decoding adapted from the Apache-2.0 driver in
 * platforms/esp-idf/components/codecraft_sht4x/src/codecraft_sht4x.c. */
#define SHT4X_HIGH_PRECISION_CMD  0xfd
#define SHT4X_CONVERSION_MS       10

static uint8_t sht4x_word_crc(const uint8_t *word)
{
    uint8_t crc = 0xff;
    for (size_t i = 0; i < 2; i++) {
        crc ^= word[i];
        for (int bit = 0; bit < 8; bit++) {
            crc = (crc & 0x80) ? (crc << 1) ^ 0x31 : crc << 1;
        }
    }
    return crc;
}

esp_err_t seeed_sht4x_read(seeed_sht4x_handle_t sensor, float *temp_c, float *rh_pct)
{
    if (temp_c == NULL || rh_pct == NULL) {
        return ESP_ERR_INVALID_ARG;
    }
    esp_err_t ret = sht4x_lock(sensor);
    if (ret != ESP_OK) {
        return ret;
    }

    const uint8_t command = SHT4X_HIGH_PRECISION_CMD;
    uint8_t raw[6];
    ret = i2c_master_transmit(sensor->dev, &command, 1, SEEED_I2C_TIMEOUT_MS);
    if (ret == ESP_OK) {
        vTaskDelay(pdMS_TO_TICKS(SHT4X_CONVERSION_MS) + 1);
        ret = i2c_master_receive(sensor->dev, raw, sizeof(raw), SEEED_I2C_TIMEOUT_MS);
    }
    xSemaphoreGive(sensor->lock);
    if (ret != ESP_OK) {
        return ret;
    }
    if (sht4x_word_crc(raw) != raw[2] || sht4x_word_crc(raw + 3) != raw[5]) {
        return ESP_ERR_INVALID_CRC;
    }

    uint16_t raw_t = (raw[0] << 8) | raw[1];
    uint16_t raw_rh = (raw[3] << 8) | raw[4];
    float humidity = -6.0f + 125.0f * raw_rh / 65535.0f;
    if (humidity < 0.0f) {
        humidity = 0.0f;
    } else if (humidity > 100.0f) {
        humidity = 100.0f;
    }
    *temp_c = -45.0f + 175.0f * raw_t / 65535.0f;
    *rh_pct = humidity;
    return ESP_OK;
}
