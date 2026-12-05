cmake_minimum_required(VERSION 3.20)

# Based on 4d-plugin-template templates/example-overlay (pinned submodule),
# plus the statically linked Rust client library (template pitfall 30).

set(PLUGIN_NAME "DBGateway" CACHE STRING "Plugin name")
project(${PLUGIN_NAME} LANGUAGES C CXX)
set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_C_STANDARD 17)

set(REPO_ROOT "${CMAKE_CURRENT_SOURCE_DIR}/..")
file(READ "${REPO_ROOT}/VERSION" PLUGIN_VERSION)
string(STRIP "${PLUGIN_VERSION}" PLUGIN_VERSION)
if(NOT PLUGIN_VERSION MATCHES "^(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)$")
    message(FATAL_ERROR "VERSION must be a numeric semantic version")
endif()
set(SDK_DIR "${REPO_ROOT}/4D-Plugin-SDK/4D Plugin API")
if(WIN32)
    set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
endif()

# ---------------------------------------------------------------- Rust core
find_program(CARGO cargo HINTS "$ENV{HOME}/.cargo/bin" "$ENV{USERPROFILE}/.cargo/bin" REQUIRED)
find_program(RUSTUP rustup HINTS "$ENV{HOME}/.cargo/bin" "$ENV{USERPROFILE}/.cargo/bin")
set(CORE_MANIFEST "${REPO_ROOT}/Cargo.toml")
set(CARGO_TARGET_DIR "${CMAKE_BINARY_DIR}/cargo")
file(GLOB_RECURSE CORE_SOURCES CONFIGURE_DEPENDS
    "${REPO_ROOT}/crates/dbgw-client/src/*.rs" "${REPO_ROOT}/crates/dbgw-protocol/src/*.rs")

if(APPLE)
    if(NOT CMAKE_OSX_DEPLOYMENT_TARGET)
        set(CMAKE_OSX_DEPLOYMENT_TARGET "11.0")
    endif()
    set(_archs ${CMAKE_OSX_ARCHITECTURES})
    if(NOT _archs)
        set(_archs ${CMAKE_HOST_SYSTEM_PROCESSOR})
    endif()
    set(CORE_LIB "${CARGO_TARGET_DIR}/libdbgw_client_universal.a")
    set(_libs "")
    set(CORE_COMMANDS "")
    foreach(_a ${_archs})
        if(_a STREQUAL "arm64")
            set(_t aarch64-apple-darwin)
        else()
            set(_t x86_64-apple-darwin)
        endif()
        if(RUSTUP)
            execute_process(COMMAND "${RUSTUP}" target add ${_t} OUTPUT_QUIET ERROR_QUIET)
        endif()
        list(APPEND CORE_COMMANDS COMMAND ${CMAKE_COMMAND} -E env
            "CARGO_TARGET_DIR=${CARGO_TARGET_DIR}"
            "MACOSX_DEPLOYMENT_TARGET=${CMAKE_OSX_DEPLOYMENT_TARGET}"
            "${CARGO}" build --release --locked -p dbgw-client --target ${_t} --manifest-path "${CORE_MANIFEST}")
        list(APPEND _libs "${CARGO_TARGET_DIR}/${_t}/release/libdbgw_client.a")
    endforeach()
    list(APPEND CORE_COMMANDS COMMAND lipo -create ${_libs} -output "${CORE_LIB}")
elseif(WIN32)
    set(_t x86_64-pc-windows-msvc)
    if(RUSTUP)
        execute_process(COMMAND "${RUSTUP}" target add ${_t} OUTPUT_QUIET ERROR_QUIET)
    endif()
    set(CORE_LIB "${CARGO_TARGET_DIR}/${_t}/release/dbgw_client.lib")
    set(CORE_COMMANDS COMMAND ${CMAKE_COMMAND} -E env
        "CARGO_TARGET_DIR=${CARGO_TARGET_DIR}"
        "RUSTFLAGS=-C target-feature=+crt-static"
        "${CARGO}" build --release --locked -p dbgw-client --target ${_t} --manifest-path "${CORE_MANIFEST}")
endif()

add_custom_command(OUTPUT "${CORE_LIB}" ${CORE_COMMANDS}
    DEPENDS ${CORE_SOURCES} "${REPO_ROOT}/crates/dbgw-client/Cargo.toml" "${REPO_ROOT}/Cargo.lock"
    VERBATIM)
add_custom_target(core_build DEPENDS "${CORE_LIB}")

# ---------------------------------------------------------------- Plugin
set(PLUGIN_SOURCES src/${PLUGIN_NAME}-4dplugin.cpp "${SDK_DIR}/4DPluginAPI.c")
set(PLUGIN_HEADERS src/${PLUGIN_NAME}-4dplugin.h src/dbgw_client.h
    "${SDK_DIR}/4DPluginAPI.h" "${SDK_DIR}/EntryPoints.h"
    "${SDK_DIR}/PublicTypes.h" "${SDK_DIR}/PrivateTypes.h" "${SDK_DIR}/Flags.h")
set(PLUGIN_RESOURCES manifest.json constants.xlf)

if(APPLE)
    add_library(${PLUGIN_NAME} MODULE ${PLUGIN_SOURCES} ${PLUGIN_HEADERS} ${PLUGIN_RESOURCES})
    set_target_properties(${PLUGIN_NAME} PROPERTIES
        BUNDLE TRUE
        BUNDLE_EXTENSION bundle
        MACOSX_BUNDLE_INFO_PLIST "${CMAKE_CURRENT_SOURCE_DIR}/Info.plist.in"
        MACOSX_BUNDLE_GUI_IDENTIFIER "com.4d.${PLUGIN_NAME}"
        MACOSX_BUNDLE_BUNDLE_VERSION "${PLUGIN_VERSION}"
        MACOSX_BUNDLE_SHORT_VERSION_STRING "${PLUGIN_VERSION}"
        LIBRARY_OUTPUT_DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}/${PLUGIN_NAME}-test/Plugins"
        LIBRARY_OUTPUT_DIRECTORY_DEBUG "${CMAKE_CURRENT_SOURCE_DIR}/${PLUGIN_NAME}-test/Plugins"
        LIBRARY_OUTPUT_DIRECTORY_RELEASE "${CMAKE_CURRENT_SOURCE_DIR}/${PLUGIN_NAME}-test/Plugins")
    set_source_files_properties(${PLUGIN_RESOURCES} PROPERTIES MACOSX_PACKAGE_LOCATION Resources)
    find_library(COREGRAPHICS_FRAMEWORK CoreGraphics REQUIRED)
    find_library(SECURITY_FRAMEWORK Security REQUIRED)
    find_library(COREFOUNDATION_FRAMEWORK CoreFoundation REQUIRED)
    target_link_libraries(${PLUGIN_NAME} PRIVATE "${COREGRAPHICS_FRAMEWORK}"
        "${CORE_LIB}" "${SECURITY_FRAMEWORK}" "${COREFOUNDATION_FRAMEWORK}" iconv)
    # Export only the entry point so the statically linked Rust code cannot
    # clash with another plugin's copy of the same symbols.
    target_link_options(${PLUGIN_NAME} PRIVATE "LINKER:-exported_symbol,_FourDPackex")
elseif(WIN32)
    add_library(${PLUGIN_NAME} SHARED ${PLUGIN_SOURCES} ${PLUGIN_HEADERS})
    set(PLUGIN_OUT_DIR "${CMAKE_CURRENT_SOURCE_DIR}/${PLUGIN_NAME}-test/Plugins/${PLUGIN_NAME}/Contents/Windows64")
    set(RESOURCE_OUT_DIR "${CMAKE_CURRENT_SOURCE_DIR}/${PLUGIN_NAME}-test/Plugins/${PLUGIN_NAME}/Contents/Resources")
    set_target_properties(${PLUGIN_NAME} PROPERTIES
        SUFFIX ".4DX"
        LINK_FLAGS "/DEF:\"${SDK_DIR}/4DPluginAPI.def\""
        RUNTIME_OUTPUT_DIRECTORY "${PLUGIN_OUT_DIR}"
        RUNTIME_OUTPUT_DIRECTORY_DEBUG "${PLUGIN_OUT_DIR}"
        RUNTIME_OUTPUT_DIRECTORY_RELEASE "${PLUGIN_OUT_DIR}")
    target_link_libraries(${PLUGIN_NAME} PRIVATE "${CORE_LIB}"
        kernel32 ntdll userenv ws2_32 dbghelp advapi32 crypt32 secur32 bcrypt ncrypt synchronization)
    add_custom_command(TARGET ${PLUGIN_NAME} POST_BUILD
        COMMAND ${CMAKE_COMMAND} -E make_directory "${RESOURCE_OUT_DIR}"
        COMMAND ${CMAKE_COMMAND} -E copy_if_different
            "${CMAKE_CURRENT_SOURCE_DIR}/manifest.json"
            "${CMAKE_CURRENT_SOURCE_DIR}/constants.xlf" "${RESOURCE_OUT_DIR}")
else()
    message(FATAL_ERROR "Only macOS and Windows plugins are supported")
endif()

add_dependencies(${PLUGIN_NAME} core_build)
target_include_directories(${PLUGIN_NAME} PRIVATE "${SDK_DIR}" src)
set_source_files_properties("${SDK_DIR}/4DPluginAPI.c" PROPERTIES LANGUAGE CXX)
target_compile_definitions(${PLUGIN_NAME} PRIVATE UNICODE _UNICODE)
