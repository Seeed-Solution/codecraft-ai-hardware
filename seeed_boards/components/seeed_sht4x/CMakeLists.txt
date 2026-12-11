# SPDX-License-Identifier: Apache-2.0

idf_component_register(SRCS "seeed_sht4x.c"
                       INCLUDE_DIRS "include"
                       REQUIRES esp_board_manager esp_driver_i2c)
