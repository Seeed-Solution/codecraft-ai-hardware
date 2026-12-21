/*
 * Copyright (c) 2026 Seeed Technology Co.,Ltd.
 *
 * SPDX-License-Identifier: Apache-2.0
 */

#pragma once

#include <stdbool.h>

/*
 * Muse Gadget 固件接入 SenseCraft Hub 的统一串口写参桥接层（serial-json-v2）。
 *
 * 为什么需要共享控制台：
 * Muse SDK 自带的串口任务已经打开并持续读取控制台字节（用于 ">sdk_token=" 行命令及单字符调试键）。
 * 若再调用 codecraft_config_start() 另起读取任务，两个任务会争抢同一串口，把一行 JSON 拆碎。
 * 因此这里以共享模式启动 codecraft_config，不安装驱动也不建任务；由 Muse 控制台把以 '{' 开头的
 * 完整行交给 codecraft_link_line() 处理，同时保留旧的 ">sdk_token=" 行命令兜底。
 */

/**
 * 启动共享模式的 serial-json-v2 配置服务，并将已持久化的 sdk_token 同步到 Muse 身份模块。
 *
 * 必须在 NVS 与 identity_init() 初始化完成后调用一次。
 * 参数：无。
 * 返回值：无（启动失败时记录错误日志并保留 ">sdk_token=" 旧路径，不中断启动）。
 */
void codecraft_link_start(void);

/**
 * 处理控制台收到的一整行文本（包含首字符 '{'，不含结尾换行符）。
 *
 * 参数：
 *   line - 以 '\0' 结尾的单行字符串。
 * 返回值：
 *   true  - 该行已被识别为配置请求并输出 JSON 应答（若写入了新 sdk_token，将在 500ms 后重启生效）；
 *   false - 服务未就绪或该行不是合法 JSON 请求，调用方应继续按原有命令逻辑处理。
 */
bool codecraft_link_line(const char *line);
