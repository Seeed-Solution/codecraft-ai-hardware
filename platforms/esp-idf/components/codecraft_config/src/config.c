// SPDX-License-Identifier: Apache-2.0
#include "codecraft_config.h"
#include "protocol.h"
#include "driver/uart.h"
#include "driver/uart_vfs.h"
#include "driver/usb_serial_jtag.h"
#include "driver/usb_serial_jtag_vfs.h"
#include "esp_random.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "nvs.h"
#include "nvs_flash.h"
#include "sdkconfig.h"
#include <inttypes.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

extern const char descriptor[] asm("_binary_cc_config_descriptor_start");
static cc_config_state_t state;
static cJSON *declaration;
static SemaphoreHandle_t mutex;
static nvs_handle_t store;
static char boot_id[17];

// ESP-IDF limits NVS namespace names to 15 characters. Bind the full identity
// in the stored record as well, so a hash collision can never expose another app's values.
static void namespace_for(const char *id, char result[16])
{
    uint64_t hash = UINT64_C(14695981039346656037);
    for (const unsigned char *p = (const unsigned char *)id; *p; p++) {
        hash ^= *p;
        hash *= UINT64_C(1099511628211);
    }
    snprintf(result, 16, "c%014" PRIx64, hash & UINT64_C(0x00ffffffffffffff));
}

static bool persist(const cJSON *values, int64_t revision)
{
    char *text = cc_config_pack_record(&state, values, revision);
    // NVS strings have a small single-value limit; blobs span multiple pages.
    bool ok = text && strlen(text) < CC_CONFIG_MAX_LINE &&
        nvs_set_blob(store, "record", text, strlen(text) + 1) == ESP_OK && nvs_commit(store) == ESP_OK;
    cJSON_free(text);
    return ok;
}

static bool restore(void)
{
    size_t size = 0;
    esp_err_t err = nvs_get_blob(store, "record", NULL, &size);
    if (err == ESP_ERR_NVS_NOT_FOUND) return true;
    if (err != ESP_OK || size < 2 || size > CC_CONFIG_MAX_LINE) return false;
    char *text = malloc(size);
    if (!text) return false;
    bool ok = nvs_get_blob(store, "record", text, &size) == ESP_OK &&
        cc_config_restore_record(&state, text, size);
    free(text);
    return ok;
}

static esp_err_t open_console(void)
{
#if CC_CONFIG_USB
    if (!usb_serial_jtag_is_driver_installed()) {
        usb_serial_jtag_driver_config_t cfg = { .rx_buffer_size = CC_CONFIG_MAX_LINE, .tx_buffer_size = 512 };
        esp_err_t err = usb_serial_jtag_driver_install(&cfg);
        if (err != ESP_OK) return err;
    }
    usb_serial_jtag_vfs_use_driver();
#else
    int port = CONFIG_ESP_CONSOLE_UART_NUM;
    // Keep the ESP-IDF console's configured pins, line rate and framing.
    if (!uart_is_driver_installed(port)) {
        esp_err_t err = uart_driver_install(port, CC_CONFIG_MAX_LINE, 1024, 0, NULL, 0);
        if (err != ESP_OK) return err;
    }
    uart_vfs_dev_use_driver(port);
#endif
    return ESP_OK;
}

// 不是 JSON 请求时返回 false，共享串口的宿主可以再按自己的命令处理这一行。
static bool dispatch(const char *line)
{
    cJSON *request = cc_config_parse(line);
    if (!request) return false;
    xSemaphoreTake(mutex, portMAX_DELAY);
    cJSON *reply = cc_config_request(&state, request);
    xSemaphoreGive(mutex);
    cJSON_Delete(request);
    char *out = reply ? cc_config_encode(reply) : NULL;
    if (out) {
        flockfile(stdout);
        fprintf(stdout, "%s\n", out);
        fflush(stdout);
        funlockfile(stdout);
        cJSON_free(out);
    }
    cJSON_Delete(reply);
    return true;
}

static void serve(void *buffer)
{
    char *line = buffer;
    size_t used = 0;
    bool discard = false;
    unsigned char bytes[128];
    for (;;) {
#if CC_CONFIG_USB
        // The reSpeaker's USB endpoint shares console output but is not stdin.
        // Reading the selected driver keeps its existing primary UART console.
        ssize_t count = usb_serial_jtag_read_bytes(bytes, sizeof(bytes), portMAX_DELAY);
#else
        ssize_t count = read(STDIN_FILENO, bytes, sizeof(bytes));
#endif
        if (count <= 0) { vTaskDelay(pdMS_TO_TICKS(10)); continue; }
        for (ssize_t i = 0; i < count; i++) {
            if (bytes[i] == '\n') {
                if (used && !discard) { line[used] = 0; dispatch(line); }
                used = 0;
                discard = false;
            } else if (!bytes[i] || used == CC_CONFIG_MAX_LINE) {
                discard = true;
            } else if (!discard) line[used++] = (char)bytes[i];
        }
    }
}

// 加载声明与已存的值。own_console 为 true 时组件自己装驱动并读串口；
// 为 false（共享串口）时由宿主读行再交给 codecraft_config_handle_line()。
// 必须只有一个任务读同一个串口：两个任务同时读会把一行字节拆给两边，双方都收不全。
static esp_err_t start(bool own_console)
{
    if (mutex) return ESP_ERR_INVALID_STATE;
    esp_err_t err = ESP_ERR_INVALID_ARG;
    const char *payload = strchr(descriptor, '\n');
    declaration = payload ? cc_config_parse(payload + 1) : NULL;
    const cJSON *schema = cJSON_GetObjectItemCaseSensitive(declaration, "schema");
    state.app_id = cJSON_GetStringValue(cJSON_GetObjectItemCaseSensitive(schema, "app_id"));
    state.fields = cJSON_GetObjectItemCaseSensitive(schema, "precheck_fields");
    const cJSON *version = cJSON_GetObjectItemCaseSensitive(schema, "schema_version");
    if (!state.app_id || !cJSON_IsNumber(version) || !cJSON_IsArray(state.fields)) goto fail;
    state.schema_version = version->valueint;
    state.values = cc_config_defaults(state.fields);
    if (!state.values) { err = ESP_ERR_NO_MEM; goto fail; }
    snprintf(boot_id, sizeof boot_id, "%08" PRIx32 "%08" PRIx32, esp_random(), esp_random());
    state.boot_id = boot_id;
    state.save = persist;
    char name[16];
    namespace_for(state.app_id, name);
    state.storage_unavailable = nvs_flash_init() != ESP_OK ||
        nvs_open(name, NVS_READWRITE, &store) != ESP_OK || !restore();
    if (!own_console) {
        mutex = xSemaphoreCreateMutex();
        if (!mutex) { err = ESP_ERR_NO_MEM; goto fail; }
        return ESP_OK;
    }
    err = open_console();
    if (err != ESP_OK) goto fail;
    mutex = xSemaphoreCreateMutex();
    char *line = malloc(CC_CONFIG_MAX_LINE + 1);
    if (!mutex || !line || xTaskCreate(serve, "cc_config", 6144, line, 4, NULL) != pdPASS) {
        free(line);
        err = ESP_ERR_NO_MEM;
        goto fail;
    }
    return ESP_OK;
fail:
    if (mutex) { vSemaphoreDelete(mutex); mutex = NULL; }
    if (store) { nvs_close(store); store = 0; }
    cJSON_Delete(state.values);
    cJSON_Delete(declaration);
    declaration = NULL;
    memset(&state, 0, sizeof(state));
    return err;
}

esp_err_t codecraft_config_start(void) { return start(true); }

esp_err_t codecraft_config_start_shared(void) { return start(false); }

bool codecraft_config_handle_line(const char *line)
{
    if (!mutex || !line) return false;
    return dispatch(line);
}

esp_err_t codecraft_config_get_integer(const char *key, int64_t *out)
{
    if (!key || !out) return ESP_ERR_INVALID_ARG;
    if (!mutex || state.storage_unavailable) return ESP_ERR_INVALID_STATE;
    xSemaphoreTake(mutex, portMAX_DELAY);
    const cJSON *value = cJSON_GetObjectItemCaseSensitive(state.values, key);
    if (cJSON_IsNumber(value)) *out = (int64_t)value->valuedouble;
    esp_err_t err = !value ? ESP_ERR_NOT_FOUND : !cJSON_IsNumber(value) ? ESP_ERR_INVALID_ARG : ESP_OK;
    xSemaphoreGive(mutex);
    return err;
}

esp_err_t codecraft_config_get_string(const char *key, char *out, size_t capacity)
{
    if (!key || !out || !capacity) return ESP_ERR_INVALID_ARG;
    if (!mutex || state.storage_unavailable) return ESP_ERR_INVALID_STATE;
    xSemaphoreTake(mutex, portMAX_DELAY);
    const cJSON *value = cJSON_GetObjectItemCaseSensitive(state.values, key);
    const char *str = cJSON_GetStringValue(value);
    esp_err_t err = ESP_OK;
    if (!value) err = ESP_ERR_NOT_FOUND;
    else if (!str) err = ESP_ERR_INVALID_ARG;
    else if (strlen(str) >= capacity) err = ESP_ERR_INVALID_SIZE;
    else memcpy(out, str, strlen(str) + 1);
    xSemaphoreGive(mutex);
    return err;
}
