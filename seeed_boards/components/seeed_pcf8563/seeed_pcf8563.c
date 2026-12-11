/* SPDX-FileCopyrightText: 2026 CodeCraft AI Hardware contributors */
/* SPDX-License-Identifier: Apache-2.0 */

#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

#include "driver/i2c_master.h"
#include "esp_log.h"

#include "esp_board_periph.h"

#include "seeed_pcf8563.h"

#define SEEED_I2C_TIMEOUT_MS  100

struct seeed_pcf8563_device {
    i2c_master_dev_handle_t  dev;
    const char              *bus_name;
};

esp_err_t seeed_pcf8563_bmgr_init(const char *bus_name, int i2c_addr, int scl_speed_hz, void **handle)
{
    if (bus_name == NULL || handle == NULL || i2c_addr < 0 || i2c_addr > 0x7f || scl_speed_hz <= 0) {
        return ESP_ERR_INVALID_ARG;
    }

    struct seeed_pcf8563_device *device = calloc(1, sizeof(*device));
    if (device == NULL) {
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
            ESP_LOGE("seeed_pcf8563", "Release %s after attach failure: %s", bus_name, esp_err_to_name(unref_ret));
        }
    }

    free(device);
    return ret;
}

esp_err_t seeed_pcf8563_bmgr_deinit(void *handle)
{
    struct seeed_pcf8563_device *device = handle;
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
    free(device);
    return ESP_OK;
}

/* Time/date register layout and 20xx convention from
 * platforms/esp-idf/components/codecraft_pcf8563/src/codecraft_pcf8563.c. */
#define PCF8563_REG_TIME_DATE  0x02
#define PCF8563_VL_FLAG        0x80

static uint8_t pcf8563_bin2bcd(uint8_t value)
{
    return ((value / 10) << 4) | (value % 10);
}

static uint8_t pcf8563_bcd2bin(uint8_t value)
{
    return (value >> 4) * 10 + (value & 0x0f);
}

static bool pcf8563_valid_time(const struct tm *time)
{
    return time->tm_year >= 100 && time->tm_year <= 199 &&
           time->tm_mon >= 0 && time->tm_mon <= 11 &&
           time->tm_mday >= 1 && time->tm_mday <= 31 &&
           time->tm_wday >= 0 && time->tm_wday <= 6 &&
           time->tm_hour >= 0 && time->tm_hour <= 23 &&
           time->tm_min >= 0 && time->tm_min <= 59 &&
           time->tm_sec >= 0 && time->tm_sec <= 59;
}

esp_err_t seeed_pcf8563_get_time(seeed_pcf8563_handle_t rtc, struct tm *time)
{
    if (time == NULL) {
        return ESP_ERR_INVALID_ARG;
    }
    if (rtc == NULL || rtc->dev == NULL) {
        return ESP_ERR_INVALID_STATE;
    }

    const uint8_t reg = PCF8563_REG_TIME_DATE;
    uint8_t raw[7];
    esp_err_t ret = i2c_master_transmit_receive(rtc->dev, &reg, 1, raw, sizeof(raw), SEEED_I2C_TIMEOUT_MS);
    if (ret != ESP_OK) {
        return ret;
    }
    if (raw[0] & PCF8563_VL_FLAG) {
        return ESP_ERR_INVALID_STATE;
    }

    /* Seconds, minutes, hours, date, weekday, month (ignore century), year. */
    const uint8_t masks[] = {0x7f, 0x7f, 0x3f, 0x3f, 0x07, 0x1f, 0xff};
    for (size_t i = 0; i < sizeof(raw); i++) {
        raw[i] &= masks[i];
        if (i != 4 && ((raw[i] & 0x0f) > 9 || (raw[i] >> 4) > 9)) {
            return ESP_ERR_INVALID_RESPONSE;
        }
    }
    const struct tm decoded = {
        .tm_sec = pcf8563_bcd2bin(raw[0]),
        .tm_min = pcf8563_bcd2bin(raw[1]),
        .tm_hour = pcf8563_bcd2bin(raw[2]),
        .tm_mday = pcf8563_bcd2bin(raw[3]),
        .tm_wday = raw[4],
        .tm_mon = pcf8563_bcd2bin(raw[5]) - 1,
        .tm_year = pcf8563_bcd2bin(raw[6]) + 100,
        .tm_yday = -1,
        .tm_isdst = -1,
    };
    if (!pcf8563_valid_time(&decoded)) {
        return ESP_ERR_INVALID_RESPONSE;
    }
    *time = decoded;
    return ESP_OK;
}

esp_err_t seeed_pcf8563_set_time(seeed_pcf8563_handle_t rtc, const struct tm *time)
{
    if (time == NULL || !pcf8563_valid_time(time)) {
        return ESP_ERR_INVALID_ARG;
    }
    if (rtc == NULL || rtc->dev == NULL) {
        return ESP_ERR_INVALID_STATE;
    }

    const uint8_t data[] = {
        PCF8563_REG_TIME_DATE,
        pcf8563_bin2bcd(time->tm_sec),
        pcf8563_bin2bcd(time->tm_min),
        pcf8563_bin2bcd(time->tm_hour),
        pcf8563_bin2bcd(time->tm_mday),
        time->tm_wday,
        pcf8563_bin2bcd(time->tm_mon + 1),
        pcf8563_bin2bcd(time->tm_year - 100),
    };
    return i2c_master_transmit(rtc->dev, data, sizeof(data), SEEED_I2C_TIMEOUT_MS);
}
