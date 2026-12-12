# vcpkg's x64-windows-static-release, plus one compiler flag: __FILE__ (in the libraries' assert and log messages) is
# written relative to this repository, so a built program carries no folder names from the PC that built it.
# build.ps1 puts vcpkg's build trees and packages under the repository for this.
set(VCPKG_TARGET_ARCHITECTURE x64)
set(VCPKG_CRT_LINKAGE static)
set(VCPKG_LIBRARY_LINKAGE static)
set(VCPKG_BUILD_TYPE release)

get_filename_component(CF_REPO_ROOT "${CMAKE_CURRENT_LIST_DIR}/../.." ABSOLUTE)
string(REPLACE "\\" "/" CF_REPO_ROOT "${CF_REPO_ROOT}")
# A path with spaces cannot pass through every port's build system as one flag: such builds keep full paths.
if(NOT CF_REPO_ROOT MATCHES " ")
    set(VCPKG_C_FLAGS "/d1trimfile:${CF_REPO_ROOT}/")
    set(VCPKG_CXX_FLAGS "/d1trimfile:${CF_REPO_ROOT}/")
endif()
