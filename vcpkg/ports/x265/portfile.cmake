# ConvertForm overlay of vcpkg's x265 port: one static library holding the 8-, 10- and 12-bit encoders
# ("multilib"), so FFmpeg's libx265 can encode Main, Main10 (HDR) and Main12 from the same build.
# It follows x265's own build/vc15-x86_64/multilib.bat. Only x64 Windows static builds are supported.

vcpkg_from_bitbucket(
    OUT_SOURCE_PATH SOURCE_PATH
    REPO multicoreware/x265_git
    REF "${VERSION}"
    SHA512 4b7d71f22f0a7f12ff93f9a01e361df2b80532cd8dac01b5465e63b5d8182f1a05c0289ad95f3aa972c963aa6cd90cb3d594f8b9a96f556a006cf7e1bdd9edda
    HEAD_REF master
    PATCHES
        disable-install-pdb.patch
        version.patch
        linkage.diff
        pkgconfig.diff
        pthread.diff
        compiler-target.diff
        neon.diff
        fix-cmake-4.patch
)

if(NOT VCPKG_TARGET_IS_WINDOWS OR NOT VCPKG_TARGET_ARCHITECTURE STREQUAL "x64" OR NOT VCPKG_LIBRARY_LINKAGE STREQUAL "static")
    message(FATAL_ERROR "This x265 overlay builds the 8/10/12-bit static library for x64 Windows only.")
endif()

vcpkg_find_acquire_program(NASM)
set(COMMON_OPTIONS
    "-DNASM_EXECUTABLE=${NASM}"
    -DENABLE_SHARED=OFF
    -DENABLE_CLI=OFF
    -DENABLE_PIC=ON
    -DENABLE_LIBNUMA=OFF
    "-DVERSION=${VERSION}"
)

set(MULTI_DIR "${CURRENT_BUILDTREES_DIR}/multilib-${TARGET_TRIPLET}")
file(REMOVE_RECURSE "${MULTI_DIR}")
file(MAKE_DIRECTORY "${MULTI_DIR}")

# Each configure call below starts from an empty build folder (vcpkg_cmake_configure removes it).
function(z_x265_build_depth depth)
    if(depth EQUAL 12)
        set(depth_options -DHIGH_BIT_DEPTH=ON -DMAIN12=ON -DEXPORT_C_API=OFF)
    else()
        set(depth_options -DHIGH_BIT_DEPTH=ON -DEXPORT_C_API=OFF)
    endif()
    vcpkg_cmake_configure(
        SOURCE_PATH "${SOURCE_PATH}/source"
        OPTIONS ${COMMON_OPTIONS} ${depth_options}
        MAYBE_UNUSED_VARIABLES ENABLE_LIBNUMA
    )
    vcpkg_cmake_build(TARGET x265-static LOGFILE_BASE "build-${depth}bit")
    file(COPY_FILE "${CURRENT_BUILDTREES_DIR}/${TARGET_TRIPLET}-rel/x265-static.lib" "${MULTI_DIR}/x265-static-main${depth}.lib")
endfunction()

z_x265_build_depth(12)
z_x265_build_depth(10)

# The 8-bit library, which exports the C API and reaches the 10- and 12-bit encoders through x265_api_get(depth).
vcpkg_cmake_configure(
    SOURCE_PATH "${SOURCE_PATH}/source"
    OPTIONS
        ${COMMON_OPTIONS}
        "-DEXTRA_LIB=${MULTI_DIR}/x265-static-main10.lib;${MULTI_DIR}/x265-static-main12.lib"
        -DLINKED_10BIT=ON
        -DLINKED_12BIT=ON
    MAYBE_UNUSED_VARIABLES ENABLE_LIBNUMA
)
vcpkg_cmake_install()

# Combine the three into the installed x265-static.lib, the name x265.pc gives (-lx265-static).
vcpkg_cmake_get_vars(cmake_vars_file)
include("${cmake_vars_file}")
file(RENAME "${CURRENT_PACKAGES_DIR}/lib/x265-static.lib" "${MULTI_DIR}/x265-static-main8.lib")
vcpkg_execute_required_process(
    COMMAND "${VCPKG_DETECTED_CMAKE_AR}" /NOLOGO /ignore:4006 /ignore:4221
        "/OUT:${CURRENT_PACKAGES_DIR}/lib/x265-static.lib"
        "${MULTI_DIR}/x265-static-main8.lib"
        "${MULTI_DIR}/x265-static-main10.lib"
        "${MULTI_DIR}/x265-static-main12.lib"
    WORKING_DIRECTORY "${MULTI_DIR}"
    LOGNAME "combine-${TARGET_TRIPLET}"
)

vcpkg_copy_pdbs()
vcpkg_fixup_pkgconfig()

file(REMOVE_RECURSE "${CURRENT_PACKAGES_DIR}/debug/include")

vcpkg_install_copyright(FILE_LIST "${SOURCE_PATH}/COPYING")
