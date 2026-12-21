/*
 * SPDX-License-Identifier: Apache-2.0
 *
 * SenseCAP Watcher push-to-talk realtime ASR. Hold the wheel to stream
 * PCM S16LE / 16 kHz / mono to the realtime session and print transcripts to
 * the USB serial console. Releasing the wheel or reaching 60 seconds sends
 * input.finish. The client never reconnects automatically or replays audio.
 */

#include "device_auth.h"
#include "bsp_audio.h"
#include "bsp_knob.h"

#include <stdio.h>
#include <string.h>

#include "cJSON.h"
#include "esp_check.h"
#include "esp_crt_bundle.h"
#include "esp_event.h"
#include "esp_http_client.h"
#include "esp_log.h"
#include "esp_netif.h"
#include "esp_random.h"
#include "esp_websocket_client.h"
#include "esp_wifi.h"
#include "freertos/FreeRTOS.h"
#include "freertos/event_groups.h"
#include "freertos/task.h"
#include "nvs_flash.h"

static const char *TAG = "ptt_asr";

#define WIFI_CONNECTED_BIT BIT0
#define FRAME_BYTES        3200 /* 100 ms of PCM S16LE / 16 kHz / mono */
#define FRAME_SAMPLES      (FRAME_BYTES / 2)
#define MAX_FRAMES         600  /* 60 s, the session audio limit */
#define RX_CAP             8192
#define HTTP_CAP           4096
#define SESSION_PATH       "/deviceapi/ai-services/v1/audio/transcriptions/realtime/sessions"

static EventGroupHandle_t s_wifi;
static int16_t s_pcm[FRAME_SAMPLES];

typedef struct {
    int id;
    int revision;
    bool final;
    bool used;
} seg_t;

typedef struct {
    char ticket[768];
    volatile bool connected;
    volatile bool ready;
    volatile bool finished;
    volatile bool failed;
    char rx[RX_CAP];
    int rx_len;
    seg_t segs[64];
} ws_ctx_t;

typedef struct {
    char data[HTTP_CAP];
    int len;
    bool overflow;
} http_body_t;

static ws_ctx_t s_ws;
static http_body_t s_http;
/* Static to keep the authenticate message off the main task stack. */
static char s_escaped[sizeof(s_ws.ticket) * 2];
static char s_auth_msg[sizeof(s_escaped) + 48];

static int json_escape(const char *in, char *out, size_t out_len)
{
    size_t o = 0;
    for (size_t i = 0; in[i] != '\0'; i++) {
        unsigned char c = (unsigned char)in[i];
        if (c < 0x20) {
            return -1;
        }
        if (c == '\\' || c == '"') {
            if (o + 2 >= out_len) {
                return -1;
            }
            out[o++] = '\\';
            out[o++] = (char)c;
            continue;
        }
        if (o + 1 >= out_len) {
            return -1;
        }
        out[o++] = (char)c;
    }
    out[o] = '\0';
    return (int)o;
}

static void wipe(char *buf, size_t len)
{
    volatile char *p = buf;
    for (size_t i = 0; i < len; i++) {
        p[i] = 0;
    }
}

static void wifi_event(void *arg, esp_event_base_t base, int32_t id, void *data)
{
    (void)arg;
    (void)data;
    if (base == WIFI_EVENT && id == WIFI_EVENT_STA_DISCONNECTED) {
        xEventGroupClearBits(s_wifi, WIFI_CONNECTED_BIT);
        esp_wifi_connect();
    } else if (base == IP_EVENT && id == IP_EVENT_STA_GOT_IP) {
        xEventGroupSetBits(s_wifi, WIFI_CONNECTED_BIT);
    }
}

static esp_err_t wifi_start(void)
{
    ESP_RETURN_ON_ERROR(esp_netif_init(), TAG, "netif");
    ESP_RETURN_ON_ERROR(esp_event_loop_create_default(), TAG, "event loop");
    esp_netif_create_default_wifi_sta();
    wifi_init_config_t cfg = WIFI_INIT_CONFIG_DEFAULT();
    ESP_RETURN_ON_ERROR(esp_wifi_init(&cfg), TAG, "wifi init");
    ESP_RETURN_ON_ERROR(esp_event_handler_register(WIFI_EVENT, ESP_EVENT_ANY_ID, wifi_event, NULL),
                        TAG, "wifi handler");
    ESP_RETURN_ON_ERROR(esp_event_handler_register(IP_EVENT, IP_EVENT_STA_GOT_IP, wifi_event, NULL),
                        TAG, "ip handler");
    wifi_config_t wifi = {0};
    strncpy((char *)wifi.sta.ssid, CONFIG_WATCHER_WIFI_SSID, sizeof(wifi.sta.ssid) - 1);
    strncpy((char *)wifi.sta.password, CONFIG_WATCHER_WIFI_PASSWORD, sizeof(wifi.sta.password) - 1);
    wifi.sta.threshold.authmode = CONFIG_WATCHER_WIFI_PASSWORD[0] ? WIFI_AUTH_WPA2_PSK : WIFI_AUTH_OPEN;
    ESP_RETURN_ON_ERROR(esp_wifi_set_mode(WIFI_MODE_STA), TAG, "mode");
    ESP_RETURN_ON_ERROR(esp_wifi_set_config(WIFI_IF_STA, &wifi), TAG, "config");
    ESP_RETURN_ON_ERROR(esp_wifi_start(), TAG, "start");
    ESP_RETURN_ON_ERROR(esp_wifi_connect(), TAG, "connect");
    return ESP_OK;
}

static bool config_ready(void)
{
    bool ok = true;
    if (CONFIG_WATCHER_WIFI_SSID[0] == '\0') {
        printf("Missing Wi-Fi SSID (WATCHER_WIFI_SSID)\n");
        ok = false;
    }
    if (CONFIG_WATCHER_API_ORIGIN[0] == '\0') {
        printf("Missing API origin (WATCHER_API_ORIGIN)\n");
        ok = false;
    }
    if (CONFIG_WATCHER_DEVICE_EUI[0] == '\0' || CONFIG_WATCHER_DEVICE_KEY[0] == '\0') {
        printf("Missing device EUI or DeviceKey\n");
        ok = false;
    }
    return ok;
}

static bool wheel_pressed(void)
{
    return bsp_knob_button_pressed();
}

static bool wait_flag(volatile bool *flag, int timeout_ms, bool stop_on_release)
{
    int left = timeout_ms;
    while (left > 0) {
        if (*flag) {
            return true;
        }
        if (stop_on_release && !wheel_pressed()) {
            return false;
        }
        vTaskDelay(pdMS_TO_TICKS(20));
        left -= 20;
    }
    return *flag;
}

static bool session_id_ok(const char *id)
{
    size_t n = strlen(id);
    if (n < 8 || n > 64) {
        return false;
    }
    for (size_t i = 0; i < n; i++) {
        char c = id[i];
        if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
              c == '-' || c == '_')) {
            return false;
        }
    }
    return true;
}

static bool origin_host(const char *origin, const char **host)
{
    if (strncmp(origin, "https://", 8) != 0) {
        return false;
    }
    *host = origin + 8;
    if (**host == '\0' || strchr(*host, '/') || strchr(*host, '?') || strchr(*host, '#') ||
        strchr(*host, '@') || strchr(*host, ' ')) {
        return false;
    }
    return true;
}

static esp_err_t http_event(esp_http_client_event_t *evt)
{
    if (evt->event_id != HTTP_EVENT_ON_DATA || evt->user_data == NULL || evt->data == NULL) {
        return ESP_OK;
    }
    http_body_t *body = evt->user_data;
    if (body->len < 0 || evt->data_len < 0 || body->len + evt->data_len >= HTTP_CAP) {
        body->overflow = true;
        return ESP_OK;
    }
    memcpy(body->data + body->len, evt->data, evt->data_len);
    body->len += evt->data_len;
    body->data[body->len] = '\0';
    return ESP_OK;
}

/* Creates a realtime session and returns session_id, stream_path and ticket.
 * The caller must wipe the ticket. */
static bool create_session(const char *idempotency, char *session_id, size_t session_len,
                           char *stream_path, size_t path_len, char *ticket, size_t ticket_len)
{
    const char *host = NULL;
    char url[256];
    char authorization[CODECRAFT_AUTH_HEADER_SIZE];
    bool ok = false;
    cJSON *root = NULL;

    if (!origin_host(CONFIG_WATCHER_API_ORIGIN, &host)) {
        printf("API origin must be https://host without a path\n");
        return false;
    }
    if (snprintf(url, sizeof(url), "https://%s%s", host, SESSION_PATH) >= (int)sizeof(url)) {
        return false;
    }
    if (!codecraft_device_authorization(CONFIG_WATCHER_DEVICE_EUI, CONFIG_WATCHER_DEVICE_KEY,
                                        authorization, sizeof(authorization))) {
        printf("Invalid device credential format\n");
        return false;
    }

    esp_http_client_config_t cfg = {
        .url = url,
        .method = HTTP_METHOD_POST,
        .timeout_ms = 15000,
        .crt_bundle_attach = esp_crt_bundle_attach,
        .disable_auto_redirect = true,
        .event_handler = http_event,
        .user_data = &s_http,
    };
    esp_http_client_handle_t client = esp_http_client_init(&cfg);
    if (client == NULL) {
        wipe(authorization, sizeof(authorization));
        return false;
    }
    const char *payload =
        "{\"audio\":{\"format\":\"pcm_s16le\",\"sample_rate\":16000,\"channels\":1},"
        "\"max_audio_seconds\":60}";
    esp_http_client_set_header(client, "Authorization", authorization);
    esp_http_client_set_header(client, "Content-Type", "application/json");
    esp_http_client_set_header(client, "Idempotency-Key", idempotency);
    memset(&s_http, 0, sizeof(s_http));
    esp_http_client_set_post_field(client, payload, strlen(payload));
    esp_err_t err = esp_http_client_perform(client);
    int status = esp_http_client_get_status_code(client);
    esp_http_client_cleanup(client);
    wipe(authorization, sizeof(authorization));

    if (err != ESP_OK || status != 200 || s_http.overflow) {
        printf("Session creation failed http=%d\n", status);
        return false;
    }
    root = cJSON_Parse(s_http.data);
    if (root == NULL) {
        printf("Session creation response is not valid JSON\n");
        return false;
    }
    cJSON *code = cJSON_GetObjectItem(root, "code");
    cJSON *data = cJSON_GetObjectItem(root, "data");
    cJSON *sid = data ? cJSON_GetObjectItem(data, "session_id") : NULL;
    cJSON *path = data ? cJSON_GetObjectItem(data, "stream_path") : NULL;
    cJSON *tk = data ? cJSON_GetObjectItem(data, "ticket") : NULL;
    if (!cJSON_IsNumber(code) || code->valueint != 200 || !cJSON_IsString(sid) ||
        !cJSON_IsString(path) || !cJSON_IsString(tk) || sid->valuestring == NULL ||
        path->valuestring == NULL || tk->valuestring == NULL || !session_id_ok(sid->valuestring)) {
        printf("Session creation rejected\n");
        goto done;
    }
    char expect[192];
    snprintf(expect, sizeof(expect), "%s/%s/stream", SESSION_PATH, sid->valuestring);
    if (strcmp(path->valuestring, expect) != 0 || strchr(path->valuestring, '?') != NULL ||
        strchr(path->valuestring, '#') != NULL) {
        printf("stream_path does not match the session\n");
        goto done;
    }
    if (strlen(tk->valuestring) >= ticket_len) {
        printf("Ticket too long\n");
        goto done;
    }
    snprintf(session_id, session_len, "%s", sid->valuestring);
    snprintf(stream_path, path_len, "%s", path->valuestring);
    snprintf(ticket, ticket_len, "%s", tk->valuestring);
    ok = true;
    printf("session_id=%s\n", session_id);

done:
    cJSON_Delete(root);
    return ok;
}

/* Partial text replaces a segment; ignore stale revisions and freeze finals. */
static bool note_segment(ws_ctx_t *ctx, int id, int revision, bool final)
{
    seg_t *slot = NULL;
    for (size_t i = 0; i < sizeof(ctx->segs) / sizeof(ctx->segs[0]); i++) {
        if (ctx->segs[i].used && ctx->segs[i].id == id) {
            slot = &ctx->segs[i];
            break;
        }
        if (!ctx->segs[i].used && slot == NULL) {
            slot = &ctx->segs[i];
        }
    }
    if (slot == NULL) {
        return true;
    }
    if (slot->used && (slot->final || revision <= slot->revision)) {
        return false;
    }
    slot->used = true;
    slot->id = id;
    slot->revision = revision;
    slot->final = final;
    return true;
}

static void handle_event_json(ws_ctx_t *ctx, const char *json)
{
    cJSON *root = cJSON_Parse(json);
    if (root == NULL) {
        return;
    }
    cJSON *type = cJSON_GetObjectItem(root, "type");
    if (!cJSON_IsString(type) || type->valuestring == NULL) {
        cJSON_Delete(root);
        return;
    }
    if (strcmp(type->valuestring, "session.ready") == 0) {
        ctx->ready = true;
    } else if (strcmp(type->valuestring, "transcript.partial") == 0 ||
               strcmp(type->valuestring, "transcript.final") == 0) {
        bool final = strcmp(type->valuestring, "transcript.final") == 0;
        cJSON *sid = cJSON_GetObjectItem(root, "segment_id");
        cJSON *rev = cJSON_GetObjectItem(root, "revision");
        cJSON *text = cJSON_GetObjectItem(root, "text");
        if (cJSON_IsNumber(sid) && cJSON_IsNumber(rev) && cJSON_IsString(text) &&
            text->valuestring != NULL &&
            note_segment(ctx, sid->valueint, rev->valueint, final)) {
            printf("%s\t%s\n", final ? "final" : "partial", text->valuestring);
        }
    } else if (strcmp(type->valuestring, "session.finished") == 0) {
        cJSON *billing = cJSON_GetObjectItem(root, "billing_status");
        cJSON *code = cJSON_GetObjectItem(root, "code");
        printf("session\tbilling_status=%s code=%d\n",
               cJSON_IsString(billing) && billing->valuestring ? billing->valuestring : "unknown",
               cJSON_IsNumber(code) ? code->valueint : -1);
        ctx->finished = true;
    } else if (strcmp(type->valuestring, "session.error") == 0) {
        cJSON *code = cJSON_GetObjectItem(root, "code");
        cJSON *reason = cJSON_GetObjectItem(root, "reason");
        printf("session_error\tcode=%d reason=%s\n", cJSON_IsNumber(code) ? code->valueint : -1,
               cJSON_IsString(reason) && reason->valuestring ? reason->valuestring : "");
        ctx->failed = true;
    }
    cJSON_Delete(root);
}

static void ws_event(void *arg, esp_event_base_t base, int32_t id, void *data)
{
    (void)base;
    ws_ctx_t *ctx = arg;
    esp_websocket_event_data_t *evt = data;
    if (id == WEBSOCKET_EVENT_CONNECTED) {
        ctx->connected = true;
        return;
    }
    if (id == WEBSOCKET_EVENT_DISCONNECTED || id == WEBSOCKET_EVENT_ERROR) {
        ctx->failed = true;
        return;
    }
    if (id != WEBSOCKET_EVENT_DATA || evt == NULL || evt->op_code != 0x01 || evt->data_len <= 0) {
        return;
    }
    /* Reassemble fragmented text frames before parsing. */
    if (evt->payload_offset == 0) {
        ctx->rx_len = 0;
    }
    if (evt->payload_offset != ctx->rx_len || evt->data_len > RX_CAP - ctx->rx_len - 1) {
        ctx->failed = true;
        return;
    }
    memcpy(ctx->rx + ctx->rx_len, evt->data_ptr, evt->data_len);
    ctx->rx_len += evt->data_len;
    ctx->rx[ctx->rx_len] = '\0';
    if (evt->payload_offset + evt->data_len >= evt->payload_len) {
        handle_event_json(ctx, ctx->rx);
        ctx->rx_len = 0;
    }
}

static void run_session(void)
{
    char idempotency[33];
    char session_id[65] = {0};
    char stream_path[192] = {0};
    char uri[320];
    uint8_t raw[16];
    const char *host = NULL;

    memset(&s_ws, 0, sizeof(s_ws));
    esp_fill_random(raw, sizeof(raw));
    for (int i = 0; i < 16; i++) {
        snprintf(idempotency + i * 2, 3, "%02x", raw[i]);
    }
    printf("idempotency_key=%s\n", idempotency);
    if (!create_session(idempotency, session_id, sizeof(session_id), stream_path, sizeof(stream_path),
                        s_ws.ticket, sizeof(s_ws.ticket))) {
        return;
    }
    if (!wheel_pressed()) {
        wipe(s_ws.ticket, sizeof(s_ws.ticket));
        printf("Released before streaming; no audio sent\n");
        return;
    }
    if (!origin_host(CONFIG_WATCHER_API_ORIGIN, &host) ||
        snprintf(uri, sizeof(uri), "wss://%s%s", host, stream_path) >= (int)sizeof(uri)) {
        wipe(s_ws.ticket, sizeof(s_ws.ticket));
        return;
    }

    esp_websocket_client_config_t ws_cfg = {
        .uri = uri,
        .disable_auto_reconnect = true,
        .crt_bundle_attach = esp_crt_bundle_attach,
        .buffer_size = RX_CAP,
        .task_stack = 10240,
        .network_timeout_ms = 10000,
    };
    esp_websocket_client_handle_t ws = esp_websocket_client_init(&ws_cfg);
    if (ws == NULL) {
        wipe(s_ws.ticket, sizeof(s_ws.ticket));
        return;
    }
    esp_websocket_register_events(ws, WEBSOCKET_EVENT_ANY, ws_event, &s_ws);
    if (esp_websocket_client_start(ws) != ESP_OK || !wait_flag(&s_ws.connected, 10000, true)) {
        printf("WebSocket not connected\n");
        goto close;
    }
    /* The ticket must be the first text message, sent within 3 s of connecting. */
    if (json_escape(s_ws.ticket, s_escaped, sizeof(s_escaped)) < 0) {
        wipe(s_ws.ticket, sizeof(s_ws.ticket));
        printf("Ticket cannot be encoded\n");
        goto close;
    }
    int auth_len = snprintf(s_auth_msg, sizeof(s_auth_msg),
                            "{\"type\":\"session.authenticate\",\"ticket\":\"%s\"}", s_escaped);
    wipe(s_ws.ticket, sizeof(s_ws.ticket));
    wipe(s_escaped, sizeof(s_escaped));
    int sent = (auth_len > 0 && auth_len < (int)sizeof(s_auth_msg))
                   ? esp_websocket_client_send_text(ws, s_auth_msg, auth_len, pdMS_TO_TICKS(1000))
                   : -1;
    wipe(s_auth_msg, sizeof(s_auth_msg));
    if (sent < 0) {
        printf("Authenticate message not sent\n");
        goto close;
    }
    if (!wait_flag(&s_ws.ready, 5000, true) || s_ws.failed) {
        printf("session.ready not received\n");
        goto close;
    }

    /* esp_codec_dev_read() blocks for one 100 ms frame, which paces sending in realtime. */
    for (int frame = 0; frame < MAX_FRAMES && wheel_pressed() && !s_ws.failed; frame++) {
        if (esp_codec_dev_read(bsp_audio_get_mic(), s_pcm, sizeof(s_pcm)) != ESP_CODEC_DEV_OK) {
            printf("Microphone read failed\n");
            break;
        }
        if (esp_websocket_client_send_bin(ws, (const char *)s_pcm, sizeof(s_pcm), pdMS_TO_TICKS(1000)) !=
            (int)sizeof(s_pcm)) {
            printf("Audio send failed\n");
            s_ws.failed = true;
            break;
        }
    }
    if (s_ws.ready) {
        const char *finish = "{\"type\":\"input.finish\"}";
        esp_websocket_client_send_text(ws, finish, strlen(finish), pdMS_TO_TICKS(1000));
        int left = 22000;
        while (left > 0 && !s_ws.finished && !s_ws.failed) {
            vTaskDelay(pdMS_TO_TICKS(20));
            left -= 20;
        }
        if (!s_ws.finished) {
            printf("Session not finished; billing uncertain, idempotency_key=%s session_id=%s\n",
                   idempotency, session_id);
        }
    }

close:
    wipe(s_ws.ticket, sizeof(s_ws.ticket));
    esp_websocket_client_stop(ws);
    esp_websocket_client_destroy(ws);
}

void app_main(void)
{
    esp_err_t nvs = nvs_flash_init();
    if (nvs == ESP_ERR_NVS_NO_FREE_PAGES || nvs == ESP_ERR_NVS_NEW_VERSION_FOUND) {
        ESP_ERROR_CHECK(nvs_flash_erase());
        nvs = nvs_flash_init();
    }
    ESP_ERROR_CHECK(nvs);

    esp_err_t knob = bsp_knob_init();
    if (knob != ESP_OK) {
        printf("Wheel init failed %s\n", esp_err_to_name(knob));
    }
    esp_err_t audio = bsp_audio_init();
    if (audio != ESP_OK) {
        printf("Microphone init failed %s\n", esp_err_to_name(audio));
    }

    if (!config_ready()) {
        printf("Fill in the Watcher PTT ASR menu in menuconfig, then rebuild\n");
        return;
    }
    s_wifi = xEventGroupCreate();
    ESP_ERROR_CHECK(wifi_start());
    if (!xEventGroupWaitBits(s_wifi, WIFI_CONNECTED_BIT, pdFALSE, pdTRUE, pdMS_TO_TICKS(20000))) {
        printf("Wi-Fi not connected\n");
    } else {
        printf("Hold the wheel to start recognition; release to finish\n");
    }
    fflush(stdout);

    bool held = false;
    for (;;) {
        bool pressed = wheel_pressed();
        if (pressed && !held) {
            printf("Pressed\n");
            fflush(stdout);
            EventBits_t bits = xEventGroupGetBits(s_wifi);
            if (audio != ESP_OK) {
                printf("Microphone unavailable\n");
            } else if (bits & WIFI_CONNECTED_BIT) {
                run_session();
                while (wheel_pressed()) {
                    vTaskDelay(pdMS_TO_TICKS(20));
                }
            } else {
                printf("Wi-Fi not connected\n");
            }
        }
        held = pressed;
        vTaskDelay(pdMS_TO_TICKS(20));
    }
}
