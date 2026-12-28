/*
 * Copyright (c) 2026 Seeed Technology Co.,Ltd.
 *
 * SPDX-License-Identifier: Apache-2.0
 */

#include "sdkconfig.h"
#include "codecraft_link.h"

#if !defined(CONFIG_GADGET_SDK_TOKEN_CONSOLE) || CONFIG_GADGET_SDK_TOKEN_CONSOLE

#include <stdio.h>
#include <string.h>

#include "cJSON.h"
#include "codecraft_config.h"
#include "esp_log.h"
#include "identity.h"
#include "muse_restart.h"
#include "network_proxy.h"
#include "token_fp.h"

static const char *TAG = "link.codecraft";

/* 与 app-config.json 中声明的必填密钥键名保持一致 */
#define TOKEN_KEY "sdk_token"
/* 先把 config.set 的成功 JSON 发回上位机，留出串口排空窗口后再重启加载新身份 */
#define RESTART_DELAY_MS 500

static bool s_started;

/*
 * 将 codecraft_config NVS 中的 sdk_token 同步到 Muse 自身的身份存储。
 * Muse 的配对与会话模块只在启动阶段从 identity 读取一次 token，因此写入新值后必须触发重启。
 * 安全约束：日志仅输出不可逆指纹，严禁打印 token 明文；栈缓冲区用完立即清零。
 */
static bool sync_token(void)
{
    char token[IDENTITY_SDK_TOKEN_LEN + 2];
    esp_err_t err = codecraft_config_get_string(TOKEN_KEY, token, sizeof(token));
    if (err == ESP_ERR_NOT_FOUND) {
        return false;
    }
    bool changed = false;
    const char *current = identity_sdk_token();
    char fp[TOKEN_FP_TEXT_LEN];
    if (err != ESP_OK) {
        ESP_LOGW(TAG, "从配置存储读取 sdk_token 失败: err=%s", esp_err_to_name(err));
    } else if (!identity_sdk_token_valid(token)) {
        ESP_LOGW(TAG, "配置存储中的 sdk_token 格式非法，已忽略: len=%u", (unsigned)strlen(token));
    } else if (current && strcmp(current, token) == 0) {
        /* 当前运行态已是同一枚 token，无需重复写入和重启 */
    } else if (!identity_set_sdk_token(token)) {
        ESP_LOGE(TAG, "将 sdk_token 写入 Muse 身份存储失败: fp=%s", token_fp_text(token, fp));
    } else {
        ESP_LOGI(TAG, "已通过 serial-json-v2 同步 sdk_token（指纹=%s），即将重启生效",
                 token_fp_text(token, fp));
        changed = true;
    }
    network_proxy_wipe(token, sizeof(token));
    return changed;
}

void codecraft_link_start(void)
{
    esp_err_t err = codecraft_config_start_shared();
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "启动共享串口配置服务失败: err=%s，回退仅保留 >sdk_token= 命令",
                 esp_err_to_name(err));
        return;
    }
    s_started = true;
    ESP_LOGI(TAG, "serial-json-v2 配置服务已就绪（共享控制台模式）");
    if (sync_token()) {
        muse_restart_soon(MUSE_RESTART_SETUP);
    }
}

/*
 * 在交给 codecraft_config 落盘前先按 Muse 规则校验 mgst_ token 格式。
 * 原因：codecraft_config 仅校验字符串非空与 max_bytes<=64；若不提前拦截格式错误的 token，
 * 上位机会收到 saved=true 认为下发成功，但设备重启后会丢弃该非法 token 导致无法配网使用。
 */
static bool reject_invalid_token(const cJSON *request)
{
    const cJSON *values = cJSON_GetObjectItemCaseSensitive(request, "values");
    const cJSON *token = cJSON_GetObjectItemCaseSensitive(values, TOKEN_KEY);
    if (!token || (cJSON_IsString(token) && identity_sdk_token_valid(token->valuestring))) {
        return false;
    }
    const char *id = cJSON_GetStringValue(cJSON_GetObjectItemCaseSensitive(request, "id"));
    cJSON *reply = cJSON_CreateObject();
    char *text = NULL;
    if (reply && id && id[0] != '\0'
        && cJSON_AddStringToObject(reply, "id", id)
        && cJSON_AddFalseToObject(reply, "ok")
        && cJSON_AddStringToObject(reply, "error", "invalid_fields")) {
        text = cJSON_PrintUnformatted(reply);
    }
    if (text) {
        printf("%s\n", text);
        fflush(stdout);
    }
    cJSON_free(text);
    cJSON_Delete(reply);
    ESP_LOGW(TAG, "拒绝格式非法的 sdk_token 写入请求: id=%s", id ? id : "<empty>");
    return true;
}

bool codecraft_link_line(const char *line)
{
    if (!s_started || !line || line[0] != '{') {
        return false;
    }
    cJSON *request = cJSON_Parse(line);
    if (!request) {
        return false;
    }
    const char *op = cJSON_GetStringValue(cJSON_GetObjectItemCaseSensitive(request, "op"));
    bool is_set = op && strcmp(op, "config.set") == 0;
    bool rejected = is_set && reject_invalid_token(request);
    /* 请求树中可能包含 sdk_token 明文，使用专用擦除接口清理后再释放 */
    network_proxy_delete_json(request);
    if (rejected) {
        return true;
    }
    bool handled = codecraft_config_handle_line(line);
    if (handled && is_set && sync_token()) {
        muse_restart_soon_after(MUSE_RESTART_SETUP, RESTART_DELAY_MS);
    }
    return handled;
}

#else

void codecraft_link_start(void) {}

bool codecraft_link_line(const char *line)
{
    (void)line;
    return false;
}

#endif
