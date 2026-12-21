/*
 * Copyright (c) 2026 CodeCraft AI Hardware contributors.
 * SPDX-License-Identifier: Apache-2.0
 *
 * reTerminal D1001 button: GPIO 3, active level 1, internal pulls disabled.
 * Matches Seeed-Studio/reTerminal-D1001 factory initialization at commit
 * 5074d3b2f45626b261298e305aaf792036febc5a (active_level = 1, disable_pull).
 * Polled with debounce in a dedicated task; callbacks must stay non-blocking.
 */
#include "bsp_button.h"
#include "bsp_pins.h"

#include <stdatomic.h>

#include "driver/gpio.h"
#include "esp_check.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#define BSP_BUTTON_DEBOUNCE_MS 30
#define BSP_BUTTON_POLL_MS     20

static bool s_started;
static bsp_button_cb_t s_cb;
static void *s_cb_arg;
static atomic_bool s_pressed[BSP_BUTTON_COUNT];

static void bsp_button_task(void *arg)
{
    (void)arg;
    bool stable[BSP_BUTTON_COUNT] = {false};
    bool raw_last[BSP_BUTTON_COUNT] = {false};
    uint32_t stable_ms[BSP_BUTTON_COUNT] = {0};
    for (;;) {
        uint32_t now = xTaskGetTickCount() * portTICK_PERIOD_MS;
        for (int i = 0; i < BSP_BUTTON_COUNT; i++) {
            bool raw = gpio_get_level(BSP_PIN_BUTTON) == 1;
            if (raw != raw_last[i]) {
                raw_last[i] = raw;
                stable_ms[i] = now;
            }
            if (raw != stable[i] && now - stable_ms[i] >= BSP_BUTTON_DEBOUNCE_MS) {
                stable[i] = raw;
                atomic_store(&s_pressed[i], stable[i]);
                if (s_cb) {
                    s_cb((bsp_button_id_t)i, stable[i], s_cb_arg);
                }
            }
        }
        TickType_t wait = pdMS_TO_TICKS(BSP_BUTTON_POLL_MS);
        vTaskDelay(wait ? wait : 1);
    }
}

esp_err_t bsp_button_init(bsp_button_cb_t cb, void *arg)
{
    if (s_started) {
        return s_cb == cb && s_cb_arg == arg ? ESP_OK : ESP_ERR_INVALID_STATE;
    }
    gpio_config_t cfg = {
        .pin_bit_mask = (1ULL << BSP_PIN_BUTTON),
        .mode = GPIO_MODE_INPUT,
        .pull_up_en = GPIO_PULLUP_DISABLE,
        .pull_down_en = GPIO_PULLDOWN_DISABLE,
        .intr_type = GPIO_INTR_DISABLE,
    };
    ESP_RETURN_ON_ERROR(gpio_config(&cfg), "bsp_button", "gpio");
    s_cb = cb;
    s_cb_arg = arg;
    if (xTaskCreate(bsp_button_task, "bsp_button", 2048, NULL, 5, NULL) != pdPASS) {
        s_cb = NULL;
        s_cb_arg = NULL;
        return ESP_ERR_NO_MEM;
    }
    s_started = true;
    return ESP_OK;
}

bool bsp_button_pressed(bsp_button_id_t id)
{
    if ((unsigned)id >= BSP_BUTTON_COUNT) {
        return false;
    }
    return atomic_load(&s_pressed[id]);
}
