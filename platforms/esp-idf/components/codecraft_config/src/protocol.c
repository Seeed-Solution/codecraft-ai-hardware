// SPDX-License-Identifier: Apache-2.0
#include "protocol.h"
#include <inttypes.h>
#include <math.h>
#include <stdio.h>
#include <string.h>

// cJSON copies unescaped bytes verbatim. Accept only Unicode scalar values
// encoded in their shortest UTF-8 form before parsing a frame or NVS record.
static bool valid_utf8(const unsigned char *p)
{
    while (*p) {
        unsigned char lead = *p++;
        if (lead < 0x80) continue;
        if (lead < 0xc2 || lead > 0xf4) return false;
        if ((lead == 0xe0 && *p < 0xa0) || (lead == 0xed && *p >= 0xa0) ||
            (lead == 0xf0 && *p < 0x90) || (lead == 0xf4 && *p >= 0x90)) return false;
        unsigned remaining = lead < 0xe0 ? 1 : lead < 0xf0 ? 2 : 3;
        while (remaining--) {
            if ((*p & 0xc0) != 0x80) return false;
            p++;
        }
    }
    return true;
}

cJSON *cc_config_parse(const char *text)
{
    // Bound cJSON's recursive call depth before parsing untrusted serial data.
    if (!valid_utf8((const unsigned char *)text)) return NULL;
    unsigned depth = 0;
    bool quoted = false;
    for (const char *p = text; *p; p++) {
        if (quoted && (unsigned char)*p < 0x20) return NULL;
        if (quoted && *p == '\\') {
            if (!p[1] || strncmp(p + 1, "u0000", 5) == 0) return NULL;
            p++;
        } else if (*p == '"') {
            quoted = !quoted;
        } else if (!quoted && (*p == '{' || *p == '[')) {
            if (++depth > 8) return NULL;
        } else if (!quoted && (*p == '}' || *p == ']')) {
            if (!depth) return NULL;
            depth--;
        }
    }
    if (quoted || depth) return NULL;
    return cJSON_ParseWithOpts(text, NULL, true);
}

// cJSON can round a safe integer when choosing a short floating-point spelling.
// Only protocol output is converted; stored/in-memory values remain typed.
static cJSON *wire_copy(const cJSON *value)
{
    if (cJSON_IsNumber(value)) {
        double n = value->valuedouble;
        if (!isfinite(n) || fabs(n) > (double)CC_CONFIG_MAX_REVISION || trunc(n) != n) return NULL;
        char decimal[24];
        snprintf(decimal, sizeof decimal, "%" PRId64, (int64_t)n);
        return cJSON_CreateRaw(decimal);
    }
    if (!cJSON_IsObject(value)) return cJSON_Duplicate(value, true);
    cJSON *object = cJSON_CreateObject();
    if (!object) return NULL;
    const cJSON *item;
    cJSON_ArrayForEach(item, value) {
        cJSON *child = wire_copy(item);
        if (!child || !cJSON_AddItemToObject(object, item->string, child)) {
            cJSON_Delete(child);
            cJSON_Delete(object);
            return NULL;
        }
    }
    return object;
}

char *cc_config_encode(const cJSON *record)
{
    cJSON *wire = wire_copy(record);
    char *encoded = wire ? cJSON_PrintUnformatted(wire) : NULL;
    cJSON_Delete(wire);
    return encoded;
}

static const cJSON *field_for(const cJSON *fields, const char *key)
{
    const cJSON *field;
    cJSON_ArrayForEach(field, fields) {
        const char *name = cJSON_GetStringValue(cJSON_GetObjectItemCaseSensitive(field, "key"));
        if (name && strcmp(name, key) == 0) return field;
    }
    return NULL;
}

static bool matches(const cJSON *field, const cJSON *value)
{
    const char *type = cJSON_GetStringValue(cJSON_GetObjectItemCaseSensitive(field, "type"));
    if (!type) return false;
    if (strcmp(type, "string") == 0) {
        const cJSON *limit = cJSON_GetObjectItemCaseSensitive(field, "max_bytes");
        return cJSON_IsString(value) && (!limit || strlen(value->valuestring) <= (size_t)limit->valueint) &&
            (value->valuestring[0] ||
            !cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(field, "required")));
    }
    const cJSON *lower = cJSON_GetObjectItemCaseSensitive(field, "minimum");
    const cJSON *upper = cJSON_GetObjectItemCaseSensitive(field, "maximum");
    return strcmp(type, "integer") == 0 && cJSON_IsNumber(value) &&
        (!lower || value->valuedouble >= lower->valuedouble) &&
        (!upper || value->valuedouble <= upper->valuedouble) &&
        fabs(value->valuedouble) <= (double)CC_CONFIG_MAX_REVISION &&
        trunc(value->valuedouble) == value->valuedouble;
}

static bool put_copy(cJSON *object, const char *key, const cJSON *value)
{
    cJSON *copy = cJSON_Duplicate(value, true);
    if (!copy) return false;
    cJSON_DeleteItemFromObjectCaseSensitive(object, key);
    if (cJSON_AddItemToObject(object, key, copy)) return true;
    cJSON_Delete(copy);
    return false;
}

cJSON *cc_config_defaults(const cJSON *fields)
{
    cJSON *values = cJSON_CreateObject();
    if (!values || !cJSON_IsArray(fields)) goto fail;
    const cJSON *field;
    cJSON_ArrayForEach(field, fields) {
        const char *key = cJSON_GetStringValue(cJSON_GetObjectItemCaseSensitive(field, "key"));
        const cJSON *value = cJSON_GetObjectItemCaseSensitive(field, "default");
        if (!key || (value && (!matches(field, value) || !put_copy(values, key, value)))) goto fail;
    }
    return values;
fail:
    cJSON_Delete(values);
    return NULL;
}

bool cc_config_values_valid(const cJSON *fields, const cJSON *values, bool require_complete)
{
    if (!cJSON_IsObject(values)) return false;
    const cJSON *value;
    cJSON_ArrayForEach(value, values) {
        if (!value->string || cJSON_GetObjectItemCaseSensitive(values, value->string) != value)
            return false;
        const cJSON *field = field_for(fields, value->string);
        if (!field || !matches(field, value)) return false;
    }
    if (require_complete) {
        const cJSON *field;
        cJSON_ArrayForEach(field, fields) {
            const char *key = cJSON_GetStringValue(cJSON_GetObjectItemCaseSensitive(field, "key"));
            if (!key || (cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(field, "required")) &&
                         !cJSON_GetObjectItemCaseSensitive(values, key))) return false;
        }
    }
    return true;
}

char *cc_config_pack_record(const cc_config_state_t *state, const cJSON *values, int64_t revision)
{
    cJSON *record = cJSON_CreateObject();
    char *text = NULL;
    if (record && cJSON_AddStringToObject(record, "app_id", state->app_id) &&
        cJSON_AddNumberToObject(record, "schema_version", state->schema_version) &&
        cJSON_AddNumberToObject(record, "revision", revision) &&
        cJSON_AddItemReferenceToObject(record, "values", (cJSON *)values))
        text = cc_config_encode(record);
    cJSON_Delete(record);
    return text;
}

bool cc_config_restore_record(cc_config_state_t *state, const char *text, size_t size)
{
    if (size < 2 || size > CC_CONFIG_MAX_LINE || text[size - 1] != 0 ||
        memchr(text, 0, size - 1)) return false;
    cJSON *record = cc_config_parse(text);
    const char *id = cJSON_GetStringValue(cJSON_GetObjectItemCaseSensitive(record, "app_id"));
    const cJSON *version = cJSON_GetObjectItemCaseSensitive(record, "schema_version");
    const cJSON *rev = cJSON_GetObjectItemCaseSensitive(record, "revision");
    cJSON *values = cJSON_GetObjectItemCaseSensitive(record, "values");
    bool ok = id && strcmp(id, state->app_id) == 0 && cJSON_IsNumber(version) &&
        version->valuedouble == state->schema_version && cJSON_IsNumber(rev) &&
        rev->valuedouble >= 1 && rev->valuedouble <= (double)CC_CONFIG_MAX_REVISION &&
        trunc(rev->valuedouble) == rev->valuedouble && cc_config_values_valid(state->fields, values, true);
    if (ok) {
        state->revision = (int64_t)rev->valuedouble;
        cJSON_Delete(state->values);
        state->values = cJSON_DetachItemViaPointer(record, values);
    }
    cJSON_Delete(record);
    return ok;
}

static const char *set_values(cc_config_state_t *state, const cJSON *patch, cJSON *reply)
{
    if (!cc_config_values_valid(state->fields, patch, false)) return "invalid_fields";
    cJSON *merged = cJSON_Duplicate(state->values, true);
    if (!merged) return "out_of_memory";
    const char *error = NULL;
    const cJSON *value;
    cJSON_ArrayForEach(value, patch) {
        if (!put_copy(merged, value->string, value)) { error = "out_of_memory"; goto finish; }
    }
    if (!cc_config_values_valid(state->fields, merged, true)) { error = "invalid_fields"; goto finish; }
    // Compare scalar values exactly. cJSON_Compare uses a relative tolerance for numbers.
    bool changed = state->revision == 0 && cJSON_GetArraySize(state->fields) != 0;
    cJSON_ArrayForEach(value, patch) {
        const cJSON *prior = cJSON_GetObjectItemCaseSensitive(state->values, value->string);
        if (!prior || (cJSON_IsNumber(value) ? prior->valuedouble != value->valuedouble :
            strcmp(prior->valuestring, value->valuestring) != 0)) changed = true;
    }
    if (changed) {
        if (state->revision == CC_CONFIG_MAX_REVISION || !state->save(merged, state->revision + 1)) {
            error = "save_failed"; goto finish;
        }
        cJSON_Delete(state->values);
        state->values = merged;
        merged = NULL;
        state->revision++;
    }
    if (!cJSON_AddBoolToObject(reply, "saved", true) ||
        !cJSON_AddNumberToObject(reply, "config_revision", state->revision)) error = "out_of_memory";
finish:
    cJSON_Delete(merged);
    return error;
}

static bool get_values(const cc_config_state_t *state, cJSON *reply)
{
    cJSON *visible = cJSON_AddObjectToObject(reply, "values");
    cJSON *secrets = cJSON_AddObjectToObject(reply, "secrets_set");
    if (!visible || !secrets || !cJSON_AddNumberToObject(reply, "config_revision", state->revision))
        return false;
    const cJSON *field;
    cJSON_ArrayForEach(field, state->fields) {
        const char *key = cJSON_GetStringValue(cJSON_GetObjectItemCaseSensitive(field, "key"));
        const cJSON *value = cJSON_GetObjectItemCaseSensitive(state->values, key);
        if (cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(field, "secret"))) {
            if (!cJSON_AddBoolToObject(secrets, key, value != NULL)) return false;
        } else if (value && !put_copy(visible, key, value)) return false;
    }
    return true;
}

cJSON *cc_config_request(cc_config_state_t *state, const cJSON *request)
{
    const char *id = cJSON_GetStringValue(cJSON_GetObjectItemCaseSensitive(request, "id"));
    const char *op = cJSON_GetStringValue(cJSON_GetObjectItemCaseSensitive(request, "op"));
    if (!id || !*id || strlen(id) > 96 || !op) return NULL;
    cJSON *reply = cJSON_CreateObject();
    if (!reply || !cJSON_AddStringToObject(reply, "id", id)) goto fail;
    const char *error = NULL;
    if (strcmp(op, "config.info") == 0) {
        if (!cJSON_AddStringToObject(reply, "protocol", "serial-json-v2") ||
            !cJSON_AddStringToObject(reply, "app_id", state->app_id) ||
            !cJSON_AddNumberToObject(reply, "schema_version", state->schema_version) ||
            !cJSON_AddStringToObject(reply, "boot_id", state->boot_id)) goto fail;
    } else if (strcmp(op, "config.set") == 0) {
        if (state->storage_unavailable) error = "storage_unavailable";
        else error = set_values(state, cJSON_GetObjectItemCaseSensitive(request, "values"), reply);
    } else if (strcmp(op, "config.get") == 0) {
        if (state->storage_unavailable) error = "storage_unavailable";
        else if (!get_values(state, reply)) goto fail;
    } else error = "unknown_operation";
    if (!cJSON_AddBoolToObject(reply, "ok", !error) ||
        (error && !cJSON_AddStringToObject(reply, "error", error))) goto fail;
    return reply;
fail:
    cJSON_Delete(reply);
    return NULL;
}
