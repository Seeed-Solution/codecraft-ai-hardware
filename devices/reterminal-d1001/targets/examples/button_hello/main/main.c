/* button_hello: log edges of the GPIO 3 button. The callback only logs. */
#include "codecraft_config.h"
#include "bsp_button.h"
#include "esp_log.h"

static const char *TAG = "button_hello";

static void on_button(bsp_button_id_t id, bool pressed, void *arg)
{
    (void)arg;
    if (id != BSP_BUTTON_USER) {
        return;
    }
    ESP_LOGI(TAG, "button %s", pressed ? "pressed" : "released");
}

void app_main(void)
{
    ESP_ERROR_CHECK(codecraft_config_start());
    ESP_ERROR_CHECK(bsp_button_init(on_button, NULL));
}
