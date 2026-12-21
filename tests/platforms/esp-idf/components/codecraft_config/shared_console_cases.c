// SPDX-License-Identifier: Apache-2.0
// 在主机上跑真实的 config.c，验证共享串口模式（宿主固件自己读串口，如 Muse Gadget SDK）：
// 不装串口驱动、不起读串口任务，JSON 行由 codecraft_config_handle_line() 应答，其余行交还宿主。
// 参数 "own" 时验证原有的 codecraft_config_start() 行为不变（自己装驱动、起任务）。
#include "codecraft_config.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

const char test_descriptor[] asm("_binary_cc_config_descriptor_start") =
    "CODECRAFT_CONFIG_V2\n"
    "{\"flash_baud_rate\":115200,\"baud_rate\":115200,\"schema\":{\"app_id\":\"muse-gadget\","
    "\"schema_version\":1,\"precheck_fields\":[{\"key\":\"sdk_token\",\"name\":\"Token\","
    "\"type\":\"string\",\"secret\":true,\"required\":true,\"max_bytes\":64}]}}";

static int uart_installs, usb_installs, vfs_switches, tasks, blob_writes;
static char blob[8192];
static size_t blob_size;

SemaphoreHandle_t xSemaphoreCreateMutex(void) { return malloc(1); }
int xSemaphoreTake(SemaphoreHandle_t s, uint32_t t) { (void)s; (void)t; return 1; }
int xSemaphoreGive(SemaphoreHandle_t s) { (void)s; return 1; }
void vSemaphoreDelete(SemaphoreHandle_t s) { free(s); }
int xTaskCreate(TaskFunction_t fn, const char *n, uint32_t st, void *arg, int p, void *h)
{
    (void)fn; (void)n; (void)st; (void)p; (void)h;
    free(arg);   // serve() 不在主机上运行，它的行缓冲在这里释放
    tasks++;
    return pdPASS;
}
void vTaskDelay(uint32_t t) { (void)t; }
uint32_t esp_random(void) { return 0x12345678u; }
esp_err_t nvs_flash_init(void) { return ESP_OK; }
esp_err_t nvs_open(const char *n, int m, nvs_handle_t *out) { (void)n; (void)m; *out = 1; return ESP_OK; }
esp_err_t nvs_get_blob(nvs_handle_t h, const char *k, void *out, size_t *size)
{
    (void)h; (void)k;
    if (!blob_size) return ESP_ERR_NVS_NOT_FOUND;
    if (out) memcpy(out, blob, blob_size);
    *size = blob_size;
    return ESP_OK;
}
esp_err_t nvs_set_blob(nvs_handle_t h, const char *k, const void *data, size_t size)
{
    (void)h; (void)k;
    assert(size <= sizeof(blob));
    memcpy(blob, data, size);
    blob_size = size;
    blob_writes++;
    return ESP_OK;
}
esp_err_t nvs_commit(nvs_handle_t h) { (void)h; return ESP_OK; }
void nvs_close(nvs_handle_t h) { (void)h; }
bool uart_is_driver_installed(int port) { (void)port; return false; }
esp_err_t uart_driver_install(int p, int rx, int tx, int q, void *h, int f)
{
    (void)p; (void)rx; (void)tx; (void)q; (void)h; (void)f;
    uart_installs++;
    return ESP_OK;
}
void uart_vfs_dev_use_driver(int port) { (void)port; vfs_switches++; }
bool usb_serial_jtag_is_driver_installed(void) { return false; }
esp_err_t usb_serial_jtag_driver_install(usb_serial_jtag_driver_config_t *c) { (void)c; usb_installs++; return ESP_OK; }
void usb_serial_jtag_vfs_use_driver(void) { vfs_switches++; }
int usb_serial_jtag_read_bytes(void *b, uint32_t l, uint32_t t) { (void)b; (void)l; (void)t; return 0; }

// 处理一行并取回写到 stdout 的应答。
static bool answer(const char *line, char *reply, size_t cap)
{
    fflush(stdout);
    FILE *capture = tmpfile();
    assert(capture);
    int saved = dup(STDOUT_FILENO);
    dup2(fileno(capture), STDOUT_FILENO);
    bool handled = codecraft_config_handle_line(line);
    fflush(stdout);
    dup2(saved, STDOUT_FILENO);
    close(saved);
    rewind(capture);
    size_t n = fread(reply, 1, cap - 1, capture);
    reply[n] = 0;
    fclose(capture);
    return handled;
}

static void shared_console(void)
{
    char reply[1024];
    // 未启动时不处理，宿主可以照常把行当自己的命令。
    assert(!codecraft_config_handle_line("{\"id\":\"x\",\"op\":\"config.info\"}"));

    assert(codecraft_config_start_shared() == ESP_OK);
    assert(uart_installs == 0 && usb_installs == 0 && vfs_switches == 0 && tasks == 0);
    assert(codecraft_config_start_shared() == ESP_ERR_INVALID_STATE);
    assert(codecraft_config_start() == ESP_ERR_INVALID_STATE);

    // 宿主自己的行命令（如 Muse 的 ">sdk_token="）不归 codecraft_config 处理。
    assert(!answer("sdk_token=mgst_x", reply, sizeof reply) && reply[0] == 0);
    assert(!answer("version", reply, sizeof reply) && reply[0] == 0);

    assert(answer("{\"id\":\"n-1\",\"op\":\"config.info\"}", reply, sizeof reply));
    assert(strstr(reply, "\"id\":\"n-1\"") && strstr(reply, "\"protocol\":\"serial-json-v2\""));
    assert(strstr(reply, "\"app_id\":\"muse-gadget\"") && strstr(reply, "\"ok\":true"));

    char token[65];
    assert(codecraft_config_get_string("sdk_token", token, sizeof token) == ESP_ERR_NOT_FOUND);
    const char *value = "mgst_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    char set[256];
    snprintf(set, sizeof set, "{\"id\":\"n-2\",\"op\":\"config.set\",\"values\":{\"sdk_token\":\"%s\"}}", value);
    assert(answer(set, reply, sizeof reply));
    assert(strstr(reply, "\"saved\":true") && strstr(reply, "\"ok\":true") && blob_writes == 1);
    assert(codecraft_config_get_string("sdk_token", token, sizeof token) == ESP_OK && strcmp(token, value) == 0);

    // 读回时密钥只报“已设置”，不回显值。
    assert(answer("{\"id\":\"n-3\",\"op\":\"config.get\"}", reply, sizeof reply));
    assert(strstr(reply, "\"secrets_set\":{\"sdk_token\":true}") && !strstr(reply, value));
}

static void own_console(void)
{
    assert(codecraft_config_start() == ESP_OK);
    assert(uart_installs == 1 && vfs_switches == 1 && tasks == 1);
}

int main(int argc, char **argv)
{
    if (argc > 1 && strcmp(argv[1], "own") == 0) own_console();
    else shared_console();
    puts("shared console cases passed");
    return 0;
}
