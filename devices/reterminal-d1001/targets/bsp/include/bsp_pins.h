/*
 * Copyright (c) 2026 CodeCraft AI Hardware contributors.
 * SPDX-License-Identifier: Apache-2.0
 *
 * Pin numbers copied from Seeed-Studio/reTerminal-D1001
 * components/esp32_p4_re_terminal_d1001/include/esp32_p4_re_terminal_d1001.h
 * at commit 5074d3b2f45626b261298e305aaf792036febc5a.
 * That file's banner still says "ESP32-P4 Function EV Board"; the macros
 * below are the ones the D1001 component defines. Audio pins also appear in
 * Seeed's speaker and microphone guides. GPIO 11 is the SDIO clock here.
 * That commit sets speaker I2S data-in to GPIO_NUM_NC. The separate speaker
 * example assigns GPIO 11 to I2S data-in, which this header does not follow.
 */
#pragma once

/* button input GPIO 3 */
#define BSP_PIN_BUTTON 3

/* battery charge state GPIO 15 */
#define BSP_PIN_BAT_CHARGE_STATE 15
/* battery read GPIO 18 */
#define BSP_PIN_BAT_READ 18
/* USB insert detect GPIO 17 */
#define BSP_PIN_USB_INSERT 17
/* VSYS power-good GPIO 4 */
#define BSP_PIN_VSYS_PG 4

/* I2C SDA GPIO 20 */
#define BSP_PIN_I2C_SDA 20
/* I2C SCL GPIO 21 */
#define BSP_PIN_I2C_SCL 21

/* speaker I2S MCK GPIO 33 */
#define BSP_PIN_SPK_MCK 33
/* speaker I2S BCK GPIO 32 */
#define BSP_PIN_SPK_BCK 32
/* speaker I2S WS GPIO 31 */
#define BSP_PIN_SPK_WS 31
/* speaker I2S DO GPIO 30 */
#define BSP_PIN_SPK_DO 30

/* microphone MCLK GPIO 29 */
#define BSP_PIN_MIC_MCLK 29
/* microphone SCLK GPIO 28 */
#define BSP_PIN_MIC_SCLK 28
/* microphone LRCK GPIO 27 */
#define BSP_PIN_MIC_LRCK 27
/* microphone SDOUT GPIO 26 */
#define BSP_PIN_MIC_SDOUT 26

/* LCD backlight GPIO 14 */
#define BSP_PIN_LCD_BACKLIGHT 14
/* touch interrupt GPIO 16 */
#define BSP_PIN_TOUCH_INT 16
/* touch and camera I2C SCL GPIO 38 */
#define BSP_PIN_CAM_I2C_SCL 38
/* touch and camera I2C SDA GPIO 37 */
#define BSP_PIN_CAM_I2C_SDA 37

/* microSD D0 GPIO 39 */
#define BSP_PIN_SD_D0 39
/* microSD D1 GPIO 40 */
#define BSP_PIN_SD_D1 40
/* microSD D2 GPIO 41 */
#define BSP_PIN_SD_D2 41
/* microSD D3 GPIO 42 */
#define BSP_PIN_SD_D3 42
/* microSD CLK GPIO 43 */
#define BSP_PIN_SD_CLK 43
/* microSD CMD GPIO 44 */
#define BSP_PIN_SD_CMD 44
/* microSD power GPIO 46 */
#define BSP_PIN_SD_PWR 46
/* microSD detect GPIO 45 */
#define BSP_PIN_SD_DET 45

/* SDIO CLK GPIO 11 */
#define BSP_PIN_SDIO_CLK 11
/* SDIO CMD GPIO 6 */
#define BSP_PIN_SDIO_CMD 6
/* SDIO D0 GPIO 7 */
#define BSP_PIN_SDIO_D0 7
/* SDIO D1 GPIO 8 */
#define BSP_PIN_SDIO_D1 8
/* SDIO D2 GPIO 9 */
#define BSP_PIN_SDIO_D2 9
/* SDIO D3 GPIO 10 */
#define BSP_PIN_SDIO_D3 10
/* SDIO reset GPIO 13 */
#define BSP_PIN_SDIO_RESET 13
/* C6 TXD0 GPIO 48 */
#define BSP_PIN_C6_TXD0 48
/* C6 RXD0 GPIO 47 */
#define BSP_PIN_C6_RXD0 47
/* C6 boot GPIO 12 */
#define BSP_PIN_C6_BOOT 12

/* red LED GPIO 22 */
#define BSP_PIN_LED_R 22
/* green LED GPIO 36 */
#define BSP_PIN_LED_G 36
/* blue LED GPIO 23 */
#define BSP_PIN_LED_B 23
/* LED active level 0: committed bsp_rgb_led_duty_set lowers the duty as the percent rises. */

/* RTC interrupt GPIO 34 */
#define BSP_PIN_RTC_INT 34
/* IMU interrupt GPIO 19 */
#define BSP_PIN_IMU_INT 19
/* LTE wake host GPIO 2 */
#define BSP_PIN_LTE_WAKE 2
