// SPDX-License-Identifier: Apache-2.0
#pragma once
#include "esp_err.h"
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/** Start the serial-json-v2 service once during app_main, before using the console. */
esp_err_t codecraft_config_start(void);
/**
 * 不打开串口的启动方式，给已经自己读串口的固件用（例如 Muse Gadget SDK 的行命令控制台）。
 * 同一个串口有两个读取任务会把每行字节拆给两边，所以由调用方继续读，把每个完整行
 * （不含换行）交给 codecraft_config_handle_line()。需要构建变量 CODECRAFT_CONFIG_SHARED_CONSOLE。
 * 返回 ESP_OK；已启动返回 ESP_ERR_INVALID_STATE；声明不合法返回 ESP_ERR_INVALID_ARG。
 */
esp_err_t codecraft_config_start_shared(void);
/**
 * 处理一行 serial-json-v2 请求，应答写到 stdout。
 * 参数 line：不含换行的一行文本。返回 false 表示不是 JSON 请求（或服务未启动），
 * 调用方可以按自己的命令继续处理。
 */
bool codecraft_config_handle_line(const char *line);
/** Read the committed value or its declared default. Secrets are available only locally. */
esp_err_t codecraft_config_get_string(const char *key, char *out, size_t capacity);
esp_err_t codecraft_config_get_integer(const char *key, int64_t *out);

#ifdef __cplusplus
}
#endif
