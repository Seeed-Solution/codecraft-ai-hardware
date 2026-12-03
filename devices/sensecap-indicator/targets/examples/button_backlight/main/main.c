/* SenseCAP Indicator: white screen; each press of the top case button
 * (GPIO 38, active low) toggles the backlight. Expected result: screen
 * lights up white; pressing the button turns the backlight off/on. */
#include "codecraft_config.h"
#include <stdlib.h>

#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#include "bsp_button.h"
#include "bsp_display.h"
#include "bsp_pins.h"
#include "esp_log.h"

static const char *TAG = "button_backlight";
static TaskHandle_t s_display_owner;

static void on_button(bool pressed, void *arg)
{
    (void)arg;
    if (pressed) xTaskNotifyGive(s_display_owner);
}

void app_main(void)
{
    ESP_ERROR_CHECK(codecraft_config_start());
    esp_lcd_panel_handle_t panel = NULL;
    ESP_ERROR_CHECK(bsp_display_init(&panel));
    ESP_ERROR_CHECK(bsp_display_backlight_set(true));

    uint16_t *line = malloc(BSP_LCD_H_RES * sizeof(uint16_t));
    configASSERT(line);
    for (int x = 0; x < BSP_LCD_H_RES; x++) {
        line[x] = 0xFFFF;
    }
    for (int y = 0; y < BSP_LCD_V_RES; y++) {
        ESP_ERROR_CHECK(esp_lcd_panel_draw_bitmap(panel, 0, y, BSP_LCD_H_RES,
                                                  y + 1, line));
    }
    free(line);

    /* This button API has no user argument; the callback uses a startup-bound
     * owner handle instead. All display operations remain in this task. */
    s_display_owner = xTaskGetCurrentTaskHandle();
    ESP_ERROR_CHECK(bsp_button_init(on_button));
    ESP_LOGI(TAG, "white screen — press the top button to toggle backlight");
    for (;;) {
        if (ulTaskNotifyTake(pdFALSE, portMAX_DELAY)) {
            bool now = !bsp_display_backlight_get();
            ESP_ERROR_CHECK(bsp_display_backlight_set(now));
            ESP_LOGI(TAG, "button pressed -> backlight %s", now ? "ON" : "OFF");
        }
    }
}
