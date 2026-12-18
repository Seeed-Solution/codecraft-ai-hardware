# Copyright (c) 2026 CodeCraft AI Hardware contributors.
# SPDX-License-Identifier: Apache-2.0
# Each native example owns an explicit BSP composition. There is no implicit
# all-peripheral fallback: an exported project carries only its chosen inputs.
idf_build_get_property(codecraft_project_dir PROJECT_DIR)
include("${codecraft_project_dir}/bsp.cmake")
# SDK objects can be shared between exports once their DWARF compilation
# directory has a stable name. Keep source locations and __FILE__ macros intact.
if(NOT CMAKE_SCRIPT_MODE_FILE AND CCACHE_ENABLE AND CCACHE_FOUND AND
   NOT CONFIG_APP_REPRODUCIBLE_BUILD)
    idf_build_get_property(codecraft_build_dir BUILD_DIR)
    idf_build_get_property(codecraft_gdb_map GDBINIT_FILES_PREFIX_MAP)
    if(codecraft_gdb_map AND NOT codecraft_build_dir MATCHES "[\r\n]")
        idf_build_set_property(COMPILE_OPTIONS
            "-fdebug-prefix-map=${codecraft_build_dir}=/CODECRAFT_BUILD" APPEND)
        string(REPLACE "\\" "\\\\" codecraft_gdb_dir "${codecraft_build_dir}")
        string(REPLACE "\"" "\\\"" codecraft_gdb_dir "${codecraft_gdb_dir}")
        file(APPEND "${codecraft_gdb_map}"
            "set substitute-path /CODECRAFT_BUILD \"${codecraft_gdb_dir}\"\n")
    endif()
endif()
if(NOT CODECRAFT_BSP_SOURCES OR NOT CODECRAFT_BSP_REQUIRES)
    message(FATAL_ERROR "The project must declare its BSP sources and requirements")
endif()
# Register from the BSP CMakeLists.txt so ESP-IDF keeps its component directory.
