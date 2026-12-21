// SPDX-License-Identifier: Apache-2.0
#pragma once
#include "cJSON.h"
#include <stdbool.h>
#include <stdint.h>

#define CC_CONFIG_MAX_LINE 8192
#define CC_CONFIG_MAX_REVISION 9007199254740991LL

typedef struct {
    const char *app_id;
    int schema_version;
    const cJSON *fields;
    const char *boot_id;
    cJSON *values;
    int64_t revision;
    bool storage_unavailable;
    bool (*save)(const cJSON *values, int64_t revision);
} cc_config_state_t;

cJSON *cc_config_parse(const char *text);
char *cc_config_encode(const cJSON *record);
char *cc_config_pack_record(const cc_config_state_t *state, const cJSON *values, int64_t revision);
bool cc_config_restore_record(cc_config_state_t *state, const char *text, size_t size);
cJSON *cc_config_defaults(const cJSON *fields);
bool cc_config_values_valid(const cJSON *fields, const cJSON *values, bool require_complete);
cJSON *cc_config_request(cc_config_state_t *state, const cJSON *request);
