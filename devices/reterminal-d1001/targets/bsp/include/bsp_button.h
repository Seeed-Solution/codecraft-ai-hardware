/*
 * Copyright (c) 2026 CodeCraft AI Hardware contributors.
 * SPDX-License-Identifier: Apache-2.0
 *
 * reTerminal D1001 button input GPIO 3. Seeed's factory BSP sets this GPIO
 * to active level 1 and disables the internal pull. Callbacks run in the
 * BSP button task and must stay non-blocking.
 */
#pragma once

#include <stdbool.h>

#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef enum {
    BSP_BUTTON_USER = 0,
    BSP_BUTTON_COUNT,
} bsp_button_id_t;

typedef void (*bsp_button_cb_t)(bsp_button_id_t id, bool pressed, void *arg);

/* Poll the button with debounce in a dedicated task.
 * Task-context serialized startup only; no ISR/callback initialization.
 * One process-lifetime polling task owns sampling/debounce. Repeating the
 * same callback/argument is a no-op; replacement returns INVALID_STATE.
 * GPIO/task creation failure permits retry and does not publish a callback
 * registration. GPIO configuration may remain applied after failed startup.
 * NULL callback selects polling-only mode. Callback code and arg storage must
 * remain valid until reset; no unregister/shutdown is provided. A callback
 * may run as soon as its task starts, including before init returns.
 * Callbacks must not block: queue work to another task.
 * Native GPIO/task creation has no BSP-imposed total deadline.
 *
 * pressed() atomically returns the latest debounced sample, false before a
 * sample or for an invalid id. Concurrent task reads are supported.
 * It does not wait for fresh hardware input. The worker polls nominally every
 * 20 ms (at least one tick) with 30 ms debounce; tick rounding, callback work
 * and scheduling affect latency. No maximum input/callback latency is promised.
 * The BSP reserves GPIO 3 for the process lifetime. */
esp_err_t bsp_button_init(bsp_button_cb_t cb, void *arg);

/* Level without a callback, true while the input is at active level 1. */
bool bsp_button_pressed(bsp_button_id_t id);

#ifdef __cplusplus
}
#endif
