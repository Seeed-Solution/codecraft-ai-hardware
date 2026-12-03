// SPDX-License-Identifier: Apache-2.0
#include "protocol.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>

static bool save_ok = true;
static int commits;
static char *stored;
static cc_config_state_t *writer;
static int64_t stored_revision;

static bool save(const cJSON *values, int64_t revision)
{
    if (!save_ok) return false;
    commits++;
    cJSON_free(stored);
    stored = cc_config_pack_record(writer, values, revision);
    stored_revision = revision;
    return stored != NULL;
}

static cJSON *request(cc_config_state_t *state, const char *json, bool ok)
{
    cJSON *input = cJSON_Parse(json);
    assert(input);
    cJSON *reply = cc_config_request(state, input);
    assert(reply && cJSON_IsBool(cJSON_GetObjectItemCaseSensitive(reply,"ok")));
    assert(!!cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(reply,"ok")) == ok);
    assert(strcmp(cJSON_GetObjectItemCaseSensitive(reply,"id")->valuestring,"1") == 0);
    cJSON_Delete(input);
    return reply;
}

static void test_field_bounds(void)
{
    cJSON *fields = cc_config_parse("[{\"key\":\"ssid\",\"type\":\"string\",\"max_bytes\":4},"
        "{\"key\":\"interval\",\"type\":\"integer\",\"minimum\":1,\"maximum\":3600}]");
    cc_config_state_t state = {.fields=fields,.app_id="demo",.schema_version=1,.save=save};
    writer = &state;
    state.values = cc_config_defaults(fields);
    cJSON_Delete(request(&state,"{\"id\":\"1\",\"op\":\"config.set\",\"values\":{\"ssid\":\"éé\",\"interval\":1}}",true));
    cJSON_Delete(request(&state,"{\"id\":\"1\",\"op\":\"config.set\",\"values\":{\"interval\":3600}}",true));
    cJSON_Delete(request(&state,"{\"id\":\"1\",\"op\":\"config.set\",\"values\":{\"ssid\":\"ééa\",\"interval\":2}}",false));
    cJSON_Delete(request(&state,"{\"id\":\"1\",\"op\":\"config.set\",\"values\":{\"interval\":3601}}",false));
    cJSON_Delete(request(&state,"{\"id\":\"1\",\"op\":\"config.set\",\"values\":{\"interval\":0}}",false));
    assert(state.revision == 2);
    assert(cJSON_GetObjectItemCaseSensitive(state.values,"interval")->valuedouble == 3600);
    cJSON_Delete(state.values);
    cJSON_Delete(fields);
}

int main(void)
{
    assert(!cc_config_parse("[[[[[[[[[0]]]]]]]]]"));
    assert(!cc_config_parse("\"a\xff\""));
    assert(!cc_config_parse("\"\xc0\xaf\""));
    assert(!cc_config_parse("\"\xed\xa0\x80\""));
    assert(!cc_config_parse("\"\xf4\x90\x80\x80\""));
    assert(!cc_config_parse("\"\xf0\x9f"));
    assert(!cc_config_parse("\"a\tb\""));
    cJSON *unicode = cc_config_parse("\"é中🌍\"");
    assert(unicode); cJSON_Delete(unicode);
    assert(!cc_config_parse("{\"name\":\"secret\\u0000suffix\"}"));
    cJSON *escaped = cc_config_parse("{\"name\":\"literal \\\\u0000 and [[[[[[[[[\"}");
    assert(escaped); cJSON_Delete(escaped);
    cJSON *fields = cJSON_Parse("[{\"key\":\"ssid\",\"type\":\"string\",\"required\":true},"
        "{\"key\":\"pw\",\"type\":\"string\",\"secret\":true},{\"key\":\"interval\",\"type\":\"integer\",\"default\":60}]");
    cc_config_state_t state = {.fields=fields,.app_id="demo",.schema_version=1,.boot_id="boot-1",.save=save};
    writer = &state;
    state.values = cc_config_defaults(fields);
    const char *set = "{\"id\":\"1\",\"op\":\"config.set\",\"values\":{\"ssid\":\"synthetic\",\"pw\":\"TEST-SECRET\"}}";
    const char *get = "{\"id\":\"1\",\"op\":\"config.get\"}";
    cJSON_Delete(request(&state,"{\"id\":\"1\",\"op\":\"config.info\"}",true));
    cJSON_Delete(request(&state,"{\"id\":\"1\",\"op\":\"config.set\",\"values\":{\"interval\":3}}",false));
    cJSON_Delete(request(&state,set,true));
    cJSON_Delete(request(&state,set,true));
    assert(commits == 1 && stored_revision == 1);
    cJSON_Delete(request(&state,"{\"id\":\"1\",\"op\":\"config.set\",\"values\":{\"ssid\":\"bad\",\"interval\":\"3\"}}",false));
    cJSON_Delete(request(&state,"{\"id\":\"1\",\"op\":\"config.set\",\"values\":{\"ssid\":\"bad\",\"unknown\":1}}",false));
    cJSON_Delete(request(&state,"{\"id\":\"1\",\"op\":\"config.set\",\"values\":{\"interval\":3,\"interval\":4}}",false));
    save_ok=false;
    cJSON_Delete(request(&state,"{\"id\":\"1\",\"op\":\"config.set\",\"values\":{\"interval\":4}}",false));
    assert(state.revision==1 && commits==1);
    save_ok=true;
    cJSON_Delete(request(&state,"{\"id\":\"1\",\"op\":\"config.set\",\"values\":{\"interval\":9007199254740990}}",true));
    cJSON_Delete(request(&state,"{\"id\":\"1\",\"op\":\"config.set\",\"values\":{\"interval\":9007199254740991}}",true));
    assert(commits==3);
    cJSON_Delete(state.values);
    state.values = cc_config_defaults(fields);
    state.revision=0;
    state.app_id="another-app";
    assert(!cc_config_restore_record(&state,stored,strlen(stored)+1));
    state.app_id="demo"; state.schema_version=2;
    assert(!cc_config_restore_record(&state,stored,strlen(stored)+1));
    state.schema_version=1;
    assert(!cc_config_restore_record(&state,stored,strlen(stored)));
    assert(!cc_config_restore_record(&state,"{}",3));
    assert(state.revision==0);
    assert(cc_config_restore_record(&state,stored,strlen(stored)+1));
    assert(state.revision==stored_revision);
    state.boot_id="boot-2";
    cJSON *reply=request(&state,get,true);
    char *raw=cc_config_encode(reply);
    assert(raw && strstr(raw,"9007199254740991"));
    assert(!strstr(raw,"TEST-SECRET"));
    assert(cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(cJSON_GetObjectItemCaseSensitive(reply,"secrets_set"),"pw")));
    const cJSON *values=cJSON_GetObjectItemCaseSensitive(reply,"values");
    assert(!cJSON_GetObjectItemCaseSensitive(values,"pw"));
    assert(strcmp(cJSON_GetObjectItemCaseSensitive(values,"ssid")->valuestring,"synthetic")==0);
    assert(cJSON_GetObjectItemCaseSensitive(values,"interval")->valuedouble==9007199254740991.0);
    cJSON_free(raw);
    cJSON_Delete(reply);
    state.storage_unavailable=true;
    cJSON_Delete(request(&state,get,false));
    cJSON_Delete(request(&state,set,false));
    cJSON_Delete(request(&state,"{\"id\":\"1\",\"op\":\"config.info\"}",true));
    cJSON_Delete(state.values);
    cJSON_Delete(fields);
    fields=cJSON_CreateArray();
    state.fields=fields; state.values=cc_config_defaults(fields); state.revision=0; state.storage_unavailable=false;
    cJSON_Delete(request(&state,get,true));
    cJSON_Delete(request(&state,"{\"id\":\"1\",\"op\":\"config.set\",\"values\":{}}",true));
    assert(state.revision==0 && commits==3);
    cJSON_Delete(state.values); cJSON_Delete(fields);
    test_field_bounds();
    cJSON_free(stored);
}
