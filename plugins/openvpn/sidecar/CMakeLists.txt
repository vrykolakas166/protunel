cmake_minimum_required(VERSION 3.19)
# The version comes from plugin.json, so the two never drift apart.
file(READ "${CMAKE_CURRENT_SOURCE_DIR}/../plugin.json" _plugin_json)
string(JSON PROTUNEL_PLUGIN_VERSION GET "${_plugin_json}" version)

project(protunel_vpn_openvpn LANGUAGES CXX C)

# Windows: one self-contained .exe (static CRT; vcpkg's x64-windows-static
# triplet for OpenSSL, lz4 and fmt).
if(MSVC)
    set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
endif()

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

if(POLICY CMP0169)
    cmake_policy(SET CMP0169 OLD)
endif()

include(FetchContent)

# Optional local checkouts for offline builds (e.g. from spikes/vendor).
set(OVPN3_DIR "" CACHE PATH "Path to local OpenVPN 3 checkout (skips FetchContent)")
set(ASIO_DIR "" CACHE PATH "Path to local Asio checkout (skips FetchContent)")
option(PROTUNEL_STATIC_LINK "Link C/C++ runtime and pkg-config deps statically where available" OFF)

# Always build with OpenSSL (not mbedTLS).
set(USE_MBEDTLS OFF CACHE BOOL "Use mbedTLS instead of OpenSSL" FORCE)

if(PROTUNEL_STATIC_LINK AND UNIX AND NOT APPLE)
    # Prefer archives for every find_library (lz4, OpenSSL, zlib): the
    # package then runs on a machine without libssl3/liblz4 installed.
    set(CMAKE_FIND_LIBRARY_SUFFIXES .a)
    set(OPENSSL_USE_STATIC_LIBS TRUE)
endif()

# --- Resolve OpenVPN 3 ---
if(OVPN3_DIR)
    get_filename_component(CORE_DIR "${OVPN3_DIR}" ABSOLUTE)
    if(NOT EXISTS "${CORE_DIR}/client/ovpncli.cpp")
        message(FATAL_ERROR "OVPN3_DIR='${CORE_DIR}' does not contain client/ovpncli.cpp")
    endif()
    message(STATUS "Using local OpenVPN 3 checkout: ${CORE_DIR}")
else()
    FetchContent_Declare(
        openvpn3
        GIT_REPOSITORY https://github.com/OpenVPN/openvpn3.git
        GIT_TAG 285291ace90774c8fc9ba971b632a84666deee14
        GIT_SHALLOW FALSE
    )
    FetchContent_GetProperties(openvpn3)
    if(NOT openvpn3_POPULATED)
        FetchContent_Populate(openvpn3)
    endif()
    set(CORE_DIR "${openvpn3_SOURCE_DIR}")
    message(STATUS "Fetched OpenVPN 3 into: ${CORE_DIR}")
endif()

# --- Resolve Asio ---
if(ASIO_DIR)
    get_filename_component(_asio_root "${ASIO_DIR}" ABSOLUTE)
    if(EXISTS "${_asio_root}/asio/include/asio.hpp")
        set(ASIO_INCLUDE_DIR "${_asio_root}/asio/include")
    elseif(EXISTS "${_asio_root}/include/asio.hpp")
        set(ASIO_INCLUDE_DIR "${_asio_root}/include")
    elseif(EXISTS "${_asio_root}/asio.hpp")
        set(ASIO_INCLUDE_DIR "${_asio_root}")
    else()
        message(FATAL_ERROR "ASIO_DIR='${_asio_root}' does not contain asio.hpp")
    endif()
    message(STATUS "Using local Asio include dir: ${ASIO_INCLUDE_DIR}")
else()
    FetchContent_Declare(
        asio
        GIT_REPOSITORY https://github.com/chriskohlhoff/asio.git
        GIT_TAG 18358e8d8161f7f998f8c495b1c32976f035bc81
        GIT_SHALLOW FALSE
    )
    FetchContent_GetProperties(asio)
    if(NOT asio_POPULATED)
        FetchContent_Populate(asio)
    endif()
    # Not asio/include: that is a symlink to this folder, which git on Windows
    # checks out as a text file unless symlinks are enabled.
    set(ASIO_INCLUDE_DIR "${asio_SOURCE_DIR}/include")
    message(STATUS "Fetched Asio include dir: ${ASIO_INCLUDE_DIR}")
endif()

set(DEP_DIR "${CMAKE_CURRENT_BINARY_DIR}/_deps")
list(PREPEND CMAKE_MODULE_PATH "${CORE_DIR}/cmake")
list(PREPEND CMAKE_PREFIX_PATH "${ASIO_INCLUDE_DIR}")
set(ASIO_INCLUDE_DIR "${ASIO_INCLUDE_DIR}" CACHE PATH "Asio include directory" FORCE)

include(findcoredeps)

# Replaces openvpn3's pkg-config lookup: FindOpenSSL works the same on Linux
# and with vcpkg on Windows, and can pick the static libraries.
function(add_ssl_library target)
    find_package(OpenSSL REQUIRED)
    target_compile_definitions(${target} PRIVATE -DUSE_OPENSSL)
    target_link_libraries(${target} OpenSSL::SSL OpenSSL::Crypto)
    if(OPENSSL_USE_STATIC_LIBS AND UNIX)
        # A static libcrypto still needs what it was built against.
        find_package(ZLIB)
        if(ZLIB_FOUND)
            target_link_libraries(${target} ZLIB::ZLIB)
        endif()
        target_link_libraries(${target} ${CMAKE_DL_LIBS})
    endif()
    if(WIN32)
        target_link_libraries(${target} crypt32 ws2_32 user32 advapi32 bcrypt)
    endif()
endfunction()

add_executable(protunel-vpn-openvpn
    src/main.cpp
    src/json.cpp
    src/control_channel.cpp
    src/packet_channel.cpp
    src/profile_builder.cpp
    src/tun_builder.cpp
    src/ovpn_client.cpp
)

target_include_directories(protunel-vpn-openvpn PRIVATE
    "${CMAKE_CURRENT_SOURCE_DIR}/src"
)

# Our own tun client (ovpn_client.cpp ExternTunClient): no OS tun device, packets
# go over the host's packet channel. Works on Linux and Windows alike.
target_compile_definitions(protunel-vpn-openvpn PRIVATE
    OPENVPN_EXTERNAL_TUN_FACTORY
    $<$<BOOL:${WIN32}>:NOMINMAX>
    $<$<BOOL:${WIN32}>:WIN32_LEAN_AND_MEAN>
    PROTUNEL_PLUGIN_ID="openvpn"
    PROTUNEL_PLUGIN_VERSION="${PROTUNEL_PLUGIN_VERSION}"
)

add_core_dependencies(protunel-vpn-openvpn)

if(WIN32)
    # openvpn3's Windows headers include tap-windows.h even with our own tun
    # (vcpkg port tap-windows6).
    find_path(TAP_WINDOWS_INCLUDE_DIR tap-windows.h REQUIRED)
    target_include_directories(protunel-vpn-openvpn PRIVATE ${TAP_WINDOWS_INCLUDE_DIR})
endif()

if(UNIX AND NOT APPLE)
    # Per protocol spec section 2.2: use $ORIGIN DT_RUNPATH rather than LD_LIBRARY_PATH.
    set_target_properties(protunel-vpn-openvpn PROPERTIES
        BUILD_RPATH "$ORIGIN"
        INSTALL_RPATH "$ORIGIN"
        BUILD_WITH_INSTALL_RPATH ON
    )
    if(PROTUNEL_STATIC_LINK)
        target_link_options(protunel-vpn-openvpn PRIVATE
            -static-libgcc
            -static-libstdc++
        )
    endif()
endif()
