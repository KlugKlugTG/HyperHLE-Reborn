# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

include("${CMAKE_CURRENT_LIST_DIR}/patches.cmake")

# For Apple systems, the cmake crate and our iOS toolchain file choose the
# architecture with CMAKE_OSX_ARCHITECTURES. dynarmic then builds for several
# architectures at once and wraps its source files in generated ones
# (DetectArchitecture.cmake), which can neither be patched nor grouped here.
# We only ever need one, so choose it with the flag that CMake would use:
# https://cmake.org/cmake/help/latest/variable/CMAKE_OSX_ARCHITECTURES.html
list(LENGTH CMAKE_OSX_ARCHITECTURES architecture_count)
if(architecture_count EQUAL 1)
    if(APPLE)
        foreach(language C CXX ASM)
            string(APPEND CMAKE_${language}_FLAGS
                   " -arch ${CMAKE_OSX_ARCHITECTURES}")
        endforeach()
    endif()
    # Hides the cache entry for the rest of the project.
    set(CMAKE_OSX_ARCHITECTURES "")
endif()

# build.rs injects this file into dynarmic's project() call:
# https://cmake.org/cmake/help/latest/variable/CMAKE_PROJECT_PROJECT-NAME_INCLUDE.html
#
# Compiling a guest block calls dynarmic's one-line IR and register allocator
# accessors many times per guest instruction. They are defined in other source
# files than their callers, so they are never inlined unless those files are
# compiled together:
# https://cmake.org/cmake/help/latest/prop_tgt/UNITY_BUILD.html
function(touchHLE_unity_build)
    touchHLE_patch_dynarmic()
    get_target_property(sources dynarmic SOURCES)
    # The hot part of the block compiler: IR, optimization passes, instruction
    # translation, register allocation and integer code generation. The files
    # left out define clashing names or operators.
    list(FILTER sources INCLUDE REGEX
         "(^|/)(ir|frontend/A32|backend/(x64|arm64))/.*\\.cpp$")
    list(FILTER sources EXCLUDE REGEX
         "translate/impl/|disassembler|exception_handler|vector|floating_point|constant_propagation|emit_arm64_")
    # Relative paths would mean the directory this function runs in.
    get_target_property(source_dir dynarmic SOURCE_DIR)
    list(TRANSFORM sources PREPEND "${source_dir}/" REGEX "^(ir|frontend|backend)/")
    set_source_files_properties(${sources} TARGET_DIRECTORY dynarmic
                                PROPERTIES UNITY_GROUP compiler)
    set_target_properties(dynarmic PROPERTIES
                          UNITY_BUILD ON
                          UNITY_BUILD_MODE GROUP)
    # GCC does not inline exported functions in position-independent code in
    # case a shared library replaces them. dynarmic is always linked statically.
    # https://gcc.gnu.org/onlinedocs/gcc/Optimize-Options.html#index-fsemantic-interposition
    include(CheckCXXCompilerFlag)
    check_cxx_compiler_flag(-fno-semantic-interposition
                            HAVE_NO_SEMANTIC_INTERPOSITION)
    if(HAVE_NO_SEMANTIC_INTERPOSITION)
        target_compile_options(dynarmic PRIVATE -fno-semantic-interposition)
    endif()
endfunction()
cmake_language(DEFER CALL touchHLE_unity_build)
