idf_component_register(SRCS "main.c"
    INCLUDE_DIRS "."
    REQUIRES bsp esp_psram esp_wifi esp_event esp_netif nvs_flash
             esp_http_client esp_websocket_client cjson esp-tls)
