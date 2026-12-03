// SPDX-License-Identifier: Apache-2.0
#include "bsp_wifi.h"
#include "codecraft_config.h"
#include "esp_event.h"
#include "esp_log.h"
#include "esp_netif.h"
#include "esp_wifi.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include <inttypes.h>

static esp_err_t configured_scan(uint16_t *count)
{
    // ESP-IDF esp_wifi_types_generic.h reserves one extra byte for the terminator.
    char ssid[sizeof(((wifi_ap_record_t *)0)->ssid)];
    esp_err_t err = codecraft_config_get_string("wifi_ssid", ssid, sizeof ssid);
    if (err == ESP_ERR_NOT_FOUND) return bsp_wifi_scan_count(count);
    if (err != ESP_OK) return err;
    wifi_scan_config_t scan = { .ssid = (uint8_t *)ssid };
    err = esp_wifi_scan_start(&scan, true);
    if (err != ESP_OK) return err;
    err = esp_wifi_scan_get_ap_num(count);
    esp_wifi_clear_ap_list();
    return err;
}

void app_main(void)
{
    ESP_ERROR_CHECK(codecraft_config_start());
    ESP_ERROR_CHECK(esp_netif_init());
    ESP_ERROR_CHECK(esp_event_loop_create_default());
    esp_netif_create_default_wifi_sta();
    wifi_init_config_t wifi = WIFI_INIT_CONFIG_DEFAULT();
    ESP_ERROR_CHECK(esp_wifi_init(&wifi));
    ESP_ERROR_CHECK(esp_wifi_set_storage(WIFI_STORAGE_RAM));
    ESP_ERROR_CHECK(esp_wifi_set_mode(WIFI_MODE_STA));
    ESP_ERROR_CHECK(esp_wifi_start());
    for (;;) {
        int64_t interval = 60;
        esp_err_t err = codecraft_config_get_integer("report_interval_s", &interval);
        if (err != ESP_OK) interval = 60;
        uint16_t count = 0;
        if (configured_scan(&count) == ESP_OK)
            ESP_LOGI("config_demo", "APs: %u, next scan in %" PRId64 " seconds", count, interval);
        vTaskDelay(pdMS_TO_TICKS(interval * 1000));
    }
}
