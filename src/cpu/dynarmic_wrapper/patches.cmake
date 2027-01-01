# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Build dynarmic's backend for the target with the changes in the *.patch
# files. Only the files the patches touch are copied and patched; the submodule
# stays untouched.
function(touchHLE_patch_dynarmic)
    get_target_property(sources dynarmic SOURCES)
    get_target_property(source_dir dynarmic SOURCE_DIR)
    if("backend/arm64/address_space.cpp" IN_LIST sources)
        # Applied in this order.
        set(patch_files
            arm64_fast_dispatch.patch
            arm64_fpsr.patch
            arm64_fpcr.patch
            arm64_halt_reason.patch)
        set(files
            backend/arm64/address_space.h
            backend/arm64/address_space.cpp
            backend/arm64/a32_address_space.cpp
            backend/arm64/a64_address_space.cpp
            backend/arm64/emit_arm64_a32.cpp
            backend/arm64/emit_arm64_a64.cpp
            backend/arm64/emit_arm64_packed.cpp
            backend/arm64/emit_arm64_vector_floating_point.cpp
            backend/arm64/fpsr_manager.cpp
            backend/arm64/fpsr_manager.h)
    elseif("backend/x64/a32_interface.cpp" IN_LIST sources)
        set(patch_files x64_compile_mxcsr.patch)
        set(files backend/x64/a32_interface.cpp)
    else()
        message(FATAL_ERROR "Unknown dynarmic backend")
    endif()
    list(TRANSFORM patch_files PREPEND "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/")
    set(staging "${CMAKE_BINARY_DIR}/touchHLE_patching")
    set(patched "${CMAKE_BINARY_DIR}/touchHLE_patched")

    file(REMOVE_RECURSE "${staging}")
    foreach(file IN LISTS files)
        configure_file("${source_dir}/${file}"
                       "${staging}/src/dynarmic/${file}" COPYONLY)
    endforeach()

    find_package(Git REQUIRED)
    # Without the ceiling, git would find the repository the build directory is
    # in, and skip files outside of its index.
    execute_process(
        COMMAND "${CMAKE_COMMAND}" -E env
                "GIT_CEILING_DIRECTORIES=${CMAKE_BINARY_DIR}"
                "${GIT_EXECUTABLE}" apply --ignore-whitespace ${patch_files}
        WORKING_DIRECTORY "${staging}"
        RESULT_VARIABLE result
        ERROR_VARIABLE error)
    if(NOT result EQUAL 0)
        message(FATAL_ERROR "Could not patch dynarmic: ${error}")
    endif()

    foreach(file IN LISTS files)
        file(SHA256 "${source_dir}/${file}" old_hash)
        file(SHA256 "${staging}/src/dynarmic/${file}" new_hash)
        if(old_hash STREQUAL new_hash)
            message(FATAL_ERROR "The patches did not change ${file}")
        endif()
        # Does not touch files that are already up to date.
        configure_file("${staging}/src/dynarmic/${file}"
                       "${patched}/dynarmic/${file}" COPYONLY)
    endforeach()

    foreach(file IN LISTS files)
        list(TRANSFORM sources REPLACE "^${file}$" "${patched}/dynarmic/${file}")
    endforeach()
    set_property(TARGET dynarmic PROPERTY SOURCES "${sources}")
    # Other files include the patched headers as "dynarmic/backend/….h".
    target_include_directories(dynarmic BEFORE PRIVATE "${patched}")
endfunction()
