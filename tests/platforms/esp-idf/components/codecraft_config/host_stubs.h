// SPDX-License-Identifier: Apache-2.0
// 在主机上编译 config.c 用的最小 ESP-IDF 替身：只声明 config.c 用到的接口，
// 实现在 shared_console_cases.c 里，并记录调用次数，用来断言共享串口模式不碰串口驱动。
#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef int esp_err_t;
#define ESP_OK 0
#define ESP_FAIL -1
#define ESP_ERR_NO_MEM 0x101
#define ESP_ERR_INVALID_ARG 0x102
#define ESP_ERR_INVALID_STATE 0x103
#define ESP_ERR_INVALID_SIZE 0x104
#define ESP_ERR_NOT_FOUND 0x105
#define ESP_ERR_NVS_NOT_FOUND 0x1102

#define CONFIG_ESP_CONSOLE_UART_NUM 0

typedef void *SemaphoreHandle_t;
typedef void (*TaskFunction_t)(void *);
#define portMAX_DELAY 0xffffffffu
#define pdPASS 1
#define pdMS_TO_TICKS(ms) (ms)
SemaphoreHandle_t xSemaphoreCreateMutex(void);
int xSemaphoreTake(SemaphoreHandle_t s, uint32_t ticks);
int xSemaphoreGive(SemaphoreHandle_t s);
void vSemaphoreDelete(SemaphoreHandle_t s);
int xTaskCreate(TaskFunction_t fn, const char *name, uint32_t stack, void *arg, int prio, void *handle);
void vTaskDelay(uint32_t ticks);

uint32_t esp_random(void);

typedef uint32_t nvs_handle_t;
#define NVS_READWRITE 1
esp_err_t nvs_flash_init(void);
esp_err_t nvs_open(const char *name, int mode, nvs_handle_t *out);
esp_err_t nvs_get_blob(nvs_handle_t h, const char *key, void *out, size_t *size);
esp_err_t nvs_set_blob(nvs_handle_t h, const char *key, const void *data, size_t size);
esp_err_t nvs_commit(nvs_handle_t h);
void nvs_close(nvs_handle_t h);

bool uart_is_driver_installed(int port);
esp_err_t uart_driver_install(int port, int rx, int tx, int queue, void *handle, int flags);
void uart_vfs_dev_use_driver(int port);

typedef struct { int rx_buffer_size; int tx_buffer_size; } usb_serial_jtag_driver_config_t;
bool usb_serial_jtag_is_driver_installed(void);
esp_err_t usb_serial_jtag_driver_install(usb_serial_jtag_driver_config_t *cfg);
void usb_serial_jtag_vfs_use_driver(void);
int usb_serial_jtag_read_bytes(void *buf, uint32_t len, uint32_t ticks);
