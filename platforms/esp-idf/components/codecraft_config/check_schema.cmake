# SPDX-License-Identifier: Apache-2.0
# This check runs in native idf.py builds, including portable project exports.
cmake_policy(PUSH)
cmake_policy(SET CMP0057 NEW)

function(cc_config_keys document)
    string(JSON kind TYPE "${document}")
    if(NOT kind STREQUAL "OBJECT")
        message(FATAL_ERROR "Configuration declaration must be an object")
    endif()
    string(JSON count LENGTH "${document}")
    if(count GREATER 0)
        math(EXPR last "${count} - 1")
        foreach(i RANGE 0 ${last})
            string(JSON key MEMBER "${document}" ${i})
            if(NOT key IN_LIST ARGN)
                message(FATAL_ERROR "Unknown configuration property: ${key}")
            endif()
        endforeach()
    endif()
endfunction()

function(cc_config_type document key expected)
    string(JSON actual TYPE "${document}" "${key}")
    if(NOT actual STREQUAL expected)
        message(FATAL_ERROR "Invalid type for configuration property: ${key}")
    endif()
endfunction()

function(cc_config_validate_schema document schema_file python_executable)
    # CMake's JSON decoder discards duplicate keys, and its string API cannot
    # represent embedded NUL. Check the original bytes with IDF's Python first.
    execute_process(COMMAND "${python_executable}" -I -c [=[
import json, pathlib, sys
def pairs(items):
    result = {}
    for key, value in items:
        if key in result:
            raise ValueError("duplicate configuration property")
        result[key] = value
    return result
def check_strings(value):
    if isinstance(value, str):
        if chr(0) in value: raise ValueError("NUL is not a configuration character")
        value.encode("utf-8")
    elif isinstance(value, dict):
        for key, item in value.items(): check_strings(key); check_strings(item)
    elif isinstance(value, list):
        for item in value: check_strings(item)
check_strings(json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"), object_pairs_hook=pairs))
]=] "${schema_file}" RESULT_VARIABLE raw_error ERROR_VARIABLE reason)
    if(NOT raw_error EQUAL 0)
        message(FATAL_ERROR "Invalid raw configuration declaration: ${reason}")
    endif()
    cc_config_keys("${document}" app_id schema_version precheck_fields)
    cc_config_type("${document}" app_id STRING)
    cc_config_type("${document}" schema_version NUMBER)
    cc_config_type("${document}" precheck_fields ARRAY)
    string(JSON id GET "${document}" app_id)
    string(LENGTH "${id}" length)
    string(JSON version GET "${document}" schema_version)
    string(JSON count LENGTH "${document}" precheck_fields)
    if(NOT id MATCHES "^[a-zA-Z0-9_.-]+$" OR length GREATER 96 OR
       NOT version MATCHES "^[0-9]+$" OR version LESS 1 OR version GREATER 65535 OR count GREATER 64)
        message(FATAL_ERROR "Invalid application ID, configuration version or field count")
    endif()
    if(count EQUAL 0)
        return()
    endif()
    math(EXPR last "${count} - 1")
    set(keys)
    foreach(i RANGE 0 ${last})
        string(JSON field GET "${document}" precheck_fields ${i})
        cc_config_keys("${field}" key name type default required secret)
        foreach(property key name type)
            cc_config_type("${field}" ${property} STRING)
        endforeach()
        string(JSON key GET "${field}" key)
        string(JSON name GET "${field}" name)
        string(JSON kind GET "${field}" type)
        string(STRIP "${name}" name)
        string(LENGTH "${key}" length)
        if(key IN_LIST keys OR key MATCHES "^(constructor|prototype)$" OR
           NOT key MATCHES "^[a-zA-Z][a-zA-Z0-9_]*$" OR length GREATER 64 OR name STREQUAL "" OR
           NOT kind MATCHES "^(string|integer)$")
            message(FATAL_ERROR "Invalid or duplicate application configuration field: ${key}")
        endif()
        list(APPEND keys "${key}")
        foreach(flag secret required)
            set(${flag} OFF)
            string(JSON flag_type ERROR_VARIABLE missing TYPE "${field}" "${flag}")
            if(NOT missing)
                cc_config_type("${field}" ${flag} BOOLEAN)
                string(JSON ${flag} GET "${field}" "${flag}")
            endif()
        endforeach()
        string(JSON default_type ERROR_VARIABLE missing TYPE "${field}" default)
        if(NOT missing)
            string(JSON value GET "${field}" default)
            if(secret OR (kind STREQUAL "string" AND
               (NOT default_type STREQUAL "STRING" OR (required AND value STREQUAL ""))) OR
               (kind STREQUAL "integer" AND
               (NOT default_type STREQUAL "NUMBER" OR NOT value MATCHES "^-?[0-9]+$" OR
                value LESS -9007199254740991 OR value GREATER 9007199254740991)))
                message(FATAL_ERROR "Invalid configuration default for ${key}")
            endif()
        endif()
    endforeach()
endfunction()

cmake_policy(POP)
